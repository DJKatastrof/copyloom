//! Frozen, physical-pixel desktop selection. Allocates only while capturing.
use std::{cell::RefCell, ops::Range, ptr::null_mut, sync::atomic::{AtomicBool, AtomicU32, Ordering}};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, UI::{WindowsAndMessaging::*, Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, SetCapture, ReleaseCapture, SetFocus, VK_CONTROL}, HiDpi::*}};
use tauri::{Emitter, Manager};
use windows_sys::Win32::UI::Controls::{MEASUREITEMSTRUCT, DRAWITEMSTRUCT, ODT_MENU, ODS_SELECTED};
use crate::library::{parse_capture_color, CaptureSelectionColor, CaptureVisibility, MagnifierShape, MagnifierSize};
use crate::CaptureMode;
const CANCEL_CAPTURE:u32=WM_APP+44;
static CANCEL:AtomicBool=AtomicBool::new(false);
static THREAD:AtomicU32=AtomicU32::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
pub fn active() -> bool { ACTIVE.load(Ordering::SeqCst) }
pub fn start(app: &tauri::AppHandle) {
    start_capture(app, CaptureMode::Image);
}

pub(super) fn start_capture(app: &tauri::AppHandle, mode: CaptureMode) {
    if ACTIVE.swap(true, Ordering::SeqCst) {
        CANCEL.store(true,Ordering::SeqCst);
        let id=THREAD.load(Ordering::SeqCst);
        if id!=0 { unsafe { PostThreadMessageW(id,CANCEL_CAPTURE,0,0); } }
        return;
    }
    CANCEL.store(false,Ordering::SeqCst);
    let app = app.clone();
    let failed = app.clone();
    if let Err(error) = std::thread::Builder::new().name("copyloom-capture".into()).spawn(move || {
        let result = unsafe { capture(&app, mode) };
        ACTIVE.store(false, Ordering::SeqCst);
        if let Err(error) = result { let _ = app.emit("runtime:error", error); }
    }) { ACTIVE.store(false, Ordering::SeqCst); let _ = failed.emit("runtime:error", error.to_string()); }
}
fn selection(a: (i32,i32), b: (i32,i32), w: i32, h: i32) -> Option<RECT> {
    let rect = RECT { left: a.0.min(b.0).clamp(0,w), top: a.1.min(b.1).clamp(0,h), right: a.0.max(b.0).clamp(0,w), bottom: a.1.max(b.1).clamp(0,h) };
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}
/// Full-desktop top-down 32-bit DIB selected into its own memory DC.
struct Surface { dc: HDC, bitmap: HBITMAP, old: HGDIOBJ, bits: *mut u8, len: usize }
impl Surface {
    unsafe fn new(screen:HDC,info:&BITMAPINFO)->Option<Surface> {
        let dc=CreateCompatibleDC(screen); let mut bits=null_mut(); let bitmap=CreateDIBSection(screen,info,DIB_RGB_COLORS,&mut bits,null_mut(),0);
        if dc.is_null() || bitmap.is_null() { if !dc.is_null(){DeleteDC(dc);} if !bitmap.is_null(){DeleteObject(bitmap);} return None; }
        let len=info.bmiHeader.biWidth as usize*info.bmiHeader.biHeight.unsigned_abs() as usize*4;
        Some(Surface { old:SelectObject(dc,bitmap),dc,bitmap,bits:bits.cast(),len })
    }
    unsafe fn pixels(&self)->&[u8] { std::slice::from_raw_parts(self.bits,self.len) }
}
impl Drop for Surface { fn drop(&mut self) { unsafe { SelectObject(self.dc,self.old); DeleteObject(self.bitmap); DeleteDC(self.dc); } } }
/// `desktop` is the frozen snapshot and is never drawn on; `back` is the paint buffer.
struct Overlay {
    w: i32, h: i32, desktop: Surface, back: Surface,
    closing: bool, restore_focus: bool, cursor: (i32,i32), anchor: Option<(i32,i32)>, result: Option<RECT>,
    choose: bool, choosing: bool, swedish: bool, dark: bool, menu_scale: f64, action: Option<bool>,
    magnifier: CaptureVisibility,
    guides: CaptureVisibility,
    selection_color: SelectionTint,
    show_dimensions: bool,
    lens: Lens,
    lens_raster: RefCell<Option<LensRaster>>,
    ctrl_held: bool,
}
impl Overlay {
    fn pointer(&self) -> Pointer {
        let visible = |mode| mode == CaptureVisibility::Always || (mode == CaptureVisibility::HoldCtrl && self.ctrl_held);
        Pointer {
            cursor: self.cursor,
            anchor: self.anchor,
            lens: visible(self.magnifier).then_some(self.lens),
            guides: visible(self.guides),
            show_dimensions: self.show_dimensions,
        }
    }

    fn uses_ctrl(&self) -> bool {
        self.magnifier == CaptureVisibility::HoldCtrl || self.guides == CaptureVisibility::HoldCtrl
    }
}
#[derive(Clone, Copy)]
struct SelectionTint {
    bgr: [u16; 3],
    opacity: u16,
}
fn selection_tint(color: CaptureSelectionColor, custom: Option<&str>, opacity: Option<u16>) -> SelectionTint {
    let [red, green, blue] = match color {
        CaptureSelectionColor::Blue => [0, 169, 230],
        CaptureSelectionColor::Green => [82, 204, 100],
        CaptureSelectionColor::Orange => [244, 155, 72],
        CaptureSelectionColor::Purple => [164, 128, 231],
        CaptureSelectionColor::Custom => custom.and_then(parse_capture_color).unwrap_or([0, 169, 230]),
    };
    let opacity = opacity.unwrap_or(if color == CaptureSelectionColor::Custom { 55 } else { 12 }).min(100);
    SelectionTint { bgr: [blue.into(), green.into(), red.into()], opacity }
}
/// Blend the selection color over the original BGRA pixels.
fn tint(pixels: &mut [u8], SelectionTint { bgr: [blue, green, red], opacity }: SelectionTint) {
    let original = 100 - opacity;
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[0] = ((pixel[0] as u16 * original + blue * opacity) / 100) as u8;
        pixel[1] = ((pixel[1] as u16 * original + green * opacity) / 100) as u8;
        pixel[2] = ((pixel[2] as u16 * original + red * opacity) / 100) as u8;
        pixel[3] = 255;
    }
}
const MAGNIFIER_ZOOM: i32 = 6;
const MAGNIFIER_CORNER_RADIUS: f32 = 10.0;
const POINTER_RADIUS: i32 = 7;
const GUIDE_GAP: i32 = POINTER_RADIUS + 2;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Lens {
    width: i32,
    height: i32,
    shape: MagnifierShape,
}

struct LensEdge {
    x: usize,
    coverage: f32,
    inner: f32,
}

struct LensRow {
    interior: Range<usize>,
    edges: Vec<LensEdge>,
}

/// Lens geometry is fixed during a capture. Keep its antialiasing and zoom mapping off the paint path.
struct LensRaster {
    lens: Lens,
    rows: Vec<LensRow>,
    columns: Vec<(i32, Range<usize>)>,
    pixels: Vec<[u8; 4]>,
    cursor: Option<(i32, i32)>,
}

impl LensRaster {
    fn new(lens: Lens) -> Self {
        let (half_width, half_height) = (lens.width as f32 / 2.0, lens.height as f32 / 2.0);
        let radius = match lens.shape { MagnifierShape::Round => half_height, MagnifierShape::RoundedRectangle => MAGNIFIER_CORNER_RADIUS };
        let rows = (0..lens.height).map(|y| {
            let qy = (y as f32 + 0.5 - half_height).abs() - half_height + radius;
            let mut row = LensRow { interior: 0..0, edges: Vec::new() };
            for x in 0..lens.width {
                let qx = (x as f32 + 0.5 - half_width).abs() - half_width + radius;
                let (outside_x, outside_y) = (qx.max(0.0), qy.max(0.0));
                let distance = (outside_x * outside_x + outside_y * outside_y).sqrt() + qx.max(qy).min(0.0) - radius;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage == 0.0 { continue; }
                let inner = (-0.5 - distance).clamp(0.0, 1.0);
                if inner == 1.0 {
                    if row.interior.is_empty() { row.interior.start = x as usize; }
                    row.interior.end = x as usize + 1;
                } else {
                    row.edges.push(LensEdge { x: x as usize, coverage, inner });
                }
            }
            row
        }).collect();
        let center = lens.width / 2;
        let columns = (zoom_offset(-center)..=zoom_offset(center - 1)).map(|source| {
            let start = center + source * MAGNIFIER_ZOOM - MAGNIFIER_ZOOM / 2;
            let end = (start + MAGNIFIER_ZOOM).min(lens.width);
            (source, start.max(0) as usize..end as usize)
        }).collect();
        let pixels = vec![[0; 4]; (lens.width * lens.height) as usize];
        Self { lens, rows, columns, pixels, cursor: None }
    }

    fn update(&mut self, desktop: &[u8], size: (i32, i32), cursor: (i32, i32)) {
        if self.cursor == Some(cursor) { return; }
        self.cursor = Some(cursor);
        let (width, height) = (self.lens.width as usize, self.lens.height as usize);
        let (cx, cy) = (width / 2, height / 2);
        let mut previous_source_row = None;
        for y in 0..height {
            let source_y = cursor.1 + zoom_offset(y as i32 - cy as i32);
            let start = y * width;
            if previous_source_row == Some(source_y) {
                self.pixels.copy_within(start - width..start, start);
            } else {
                let row = &mut self.pixels[start..start + width];
                for (offset, range) in &self.columns {
                    let [blue, green, red] = frozen_color(desktop, size, (cursor.0 + offset, source_y)).unwrap_or([49, 38, 40]);
                    row[range.clone()].fill([blue, green, red, 255]);
                }
            }
            previous_source_row = Some(source_y);
        }

        // Apply the reticle after expanding the rows, so copies never carry it into neighboring pixels.
        for y in (0..height).filter(|y| y.abs_diff(cy) >= 9) {
            shade_lens_line(&mut self.pixels[y * width + cx]);
        }
        for x in (0..width).filter(|x| x.abs_diff(cx) >= 9) {
            shade_lens_line(&mut self.pixels[cy * width + x]);
        }
    }
}

fn zoom_offset(distance: i32) -> i32 {
    (distance + MAGNIFIER_ZOOM / 2).div_euclid(MAGNIFIER_ZOOM)
}

fn shade_lens_line(pixel: &mut [u8; 4]) {
    let [blue, green, red, _] = *pixel;
    let shade = if luminance([blue, green, red]) < 128 { 224 } else { 48 };
    for channel in &mut pixel[..3] { *channel = ((u16::from(*channel) + shade) / 2) as u8; }
}
impl Lens {
    fn new(size: MagnifierSize, shape: MagnifierShape, scale: Option<u16>) -> Self {
        let dimensions = |height| {
            let width = match shape { MagnifierShape::Round => height, MagnifierShape::RoundedRectangle => (height * 6 / 5) | 1 };
            (width * MAGNIFIER_ZOOM, height * MAGNIFIER_ZOOM)
        };
        let (width, height) = if let Some(scale) = scale {
            let (width, height) = dimensions(31);
            // Round to whole pixels while retaining the center between the two edges.
            let resize = |value: i32| ((value * i32::from(scale.clamp(50, 150)) + 100) / 200) * 2;
            (resize(width), resize(height))
        } else {
            dimensions(match size { MagnifierSize::Small => 25, MagnifierSize::Medium => 31, MagnifierSize::Large => 41 })
        };
        Self { width, height, shape }
    }

    fn rect(self, (x, y): (i32, i32), w: i32, h: i32) -> RECT {
        let place = |point: i32, extent: i32, length: i32| {
            const GAP: i32 = 12;
            let start = if point + GAP + length <= extent { point + GAP } else { point - GAP - length };
            start.clamp(0, (extent - length).max(0))
        };
        let (width, height) = (self.width, self.height);
        let (left, top) = (place(x, w, width), place(y, h, height));
        RECT { left, top, right: left + width, bottom: top + height }
    }
}
fn intersect(a:RECT,b:RECT)->Option<RECT> {
    let rect=RECT { left:a.left.max(b.left),top:a.top.max(b.top),right:a.right.min(b.right),bottom:a.bottom.min(b.bottom) };
    (rect.right>rect.left && rect.bottom>rect.top).then_some(rect)
}
/// `a` minus `b` as at most four rectangles.
fn subtract(a:RECT,b:RECT)->Vec<RECT> {
    let Some(i)=intersect(a,b) else { return vec![a]; };
    [RECT { left:a.left,top:a.top,right:a.right,bottom:i.top }, RECT { left:a.left,top:i.bottom,right:a.right,bottom:a.bottom },
     RECT { left:a.left,top:i.top,right:i.left,bottom:i.bottom }, RECT { left:i.right,top:i.top,right:a.right,bottom:i.bottom }]
        .into_iter().filter(|r|r.right>r.left && r.bottom>r.top).collect()
}
#[derive(Clone, Copy)]
struct Pointer {
    cursor: (i32, i32),
    anchor: Option<(i32, i32)>,
    lens: Option<Lens>,
    guides: bool,
    show_dimensions: bool,
}
impl Pointer {
    fn clamped_cursor(self, w: i32, h: i32) -> (i32, i32) {
        (self.cursor.0.clamp(0, w - 1), self.cursor.1.clamp(0, h - 1))
    }

    fn selection(self, w: i32, h: i32) -> Option<RECT> {
        self.anchor.and_then(|a| selection(a, self.cursor, w, h))
    }

    fn measured_selection(self, w: i32, h: i32) -> Option<RECT> {
        if self.show_dimensions { self.selection(w, h) } else { None }
    }
}
/// Overlays drawn on the desktop and selection tint for one pointer state.
fn decorations(w:i32,h:i32,pointer:Pointer)->Vec<RECT> {
    let cursor = pointer.clamped_cursor(w, h);
    let mut parts = vec![pointer_bounds(cursor)];
    if let Some(lens) = pointer.lens {
        parts.push(magnifier_bounds(lens.rect(cursor, w, h)));
    }
    if pointer.guides {
        parts.extend(guide_lines(cursor, w, h));
    }
    if let Some(selected) = pointer.selection(w, h) {
        parts.extend(selection_border(selected));
        if pointer.show_dimensions { parts.extend(label_boxes(selected)); }
    }
    parts
}
fn pointer_bounds((x, y): (i32, i32)) -> RECT {
    let radius = POINTER_RADIUS + 2;
    RECT { left: x - radius, top: y - radius, right: x + radius + 1, bottom: y + radius + 1 }
}
/// Merges rectangles whose bounding box adds little area, so overlapping magnifier bands paint once.
fn coalesce(mut rects:Vec<RECT>)->Vec<RECT> {
    let area=|r:&RECT|(r.right-r.left) as i64*(r.bottom-r.top) as i64;
    'merge: loop {
        for i in 0..rects.len() { for j in i+1..rects.len() {
            let (a,b)=(rects[i],rects[j]);
            let union=RECT { left:a.left.min(b.left),top:a.top.min(b.top),right:a.right.max(b.right),bottom:a.bottom.max(b.bottom) };
            if area(&union)<=(area(&a)+area(&b))*5/4+1024 { rects[i]=union; rects.swap_remove(j); continue 'merge; }
        } }
        return rects;
    }
}
/// Generous bounds of the width label (above/inside the top edge) and height label (beside the left edge).
fn label_boxes(s:RECT)->[RECT;2] {
    let (cx,cy)=((s.left+s.right)/2,(s.top+s.bottom)/2);
    [RECT { left:cx-64,top:s.top-32,right:cx+64,bottom:s.top+32 }, RECT { left:s.left-96,top:cy-24,right:s.left+96,bottom:cy+24 }]
}
/// Areas whose pixels can differ between two pointer states. A drag repaints edges, not the whole selection.
fn damage(w:i32,h:i32,before:Pointer,after:Pointer)->Vec<RECT> {
    let mut rects=decorations(w,h,before); rects.extend(decorations(w,h,after));
    match (before.selection(w,h),after.selection(w,h)) {
        (Some(a),Some(b)) => { rects.extend(subtract(a,b)); rects.extend(subtract(b,a)); }
        (Some(s),None)|(None,Some(s)) => rects.push(s),
        (None,None) => {}
    }
    let screen=RECT { left:0,top:0,right:w,bottom:h };
    rects.into_iter().filter_map(|rect|intersect(rect,screen)).collect()
}
fn magnifier_bounds(rect: RECT) -> RECT {
    RECT { left: rect.left - 4, top: rect.top - 4, right: rect.right + 4, bottom: rect.bottom + 4 }
}
fn selection_border(rect: RECT) -> [RECT; 4] {
    [
        RECT { bottom: rect.top + 1, ..rect },
        RECT { top: rect.bottom - 1, ..rect },
        RECT { right: rect.left + 1, ..rect },
        RECT { left: rect.right - 1, ..rect },
    ]
}

unsafe fn draw_selection_border(state: &Overlay, selection: RECT, clip: RECT) {
    let desktop = state.desktop.pixels();
    let back = std::slice::from_raw_parts_mut(state.back.bits, state.back.len);
    for edge in selection_border(selection).into_iter().filter_map(|edge| intersect(edge, clip)) {
        for y in edge.top..edge.bottom {
            for x in edge.left..edge.right {
                let start = (y as usize * state.w as usize + x as usize) * 4;
                let [blue, green, red] = desktop[start..start + 3].try_into().unwrap();
                let shade = if luminance([blue, green, red]) < 128 { 248 } else { 108 };
                back[start..start + 4].copy_from_slice(&[shade, shade, shade, 255]);
            }
        }
    }
}
fn guide_lines((x, y): (i32, i32), w: i32, h: i32) -> [RECT; 4] {
    [
        RECT { left: x, top: 0, right: x + 1, bottom: y - GUIDE_GAP },
        RECT { left: x, top: y + GUIDE_GAP + 1, right: x + 1, bottom: h },
        RECT { left: 0, top: y, right: x - GUIDE_GAP, bottom: y + 1 },
        RECT { left: x + GUIDE_GAP + 1, top: y, right: w, bottom: y + 1 },
    ]
}
unsafe fn draw_guides(state: &Overlay, cursor: (i32, i32), clip: RECT) {
    let guides = guide_lines(cursor, state.w, state.h);
    let mut visible = guides.into_iter().filter_map(|guide| intersect(clip, guide)).peekable();
    if visible.peek().is_none() { return; }
    let desktop = state.desktop.pixels();
    let back = std::slice::from_raw_parts_mut(state.back.bits, state.back.len);
    for line in visible {
        for y in line.top as usize..line.bottom as usize {
            for x in line.left as usize..line.right as usize {
                let offset = (y * state.w as usize + x) * 4;
                let [blue, green, red] = desktop[offset..offset + 3].try_into().unwrap();
                let shade = if luminance([blue, green, red]) < 128 { 184 } else { 76 };
                // Blend neutral gray into the desktop for a subtle line on light and dark areas.
                let blend = |channel| ((u16::from(channel) * 3 + shade * 2) / 5) as u8;
                back[offset..offset + 4].copy_from_slice(&[
                    blend(desktop[offset]), blend(desktop[offset + 1]), blend(desktop[offset + 2]), 255,
                ]);
            }
        }
    }
}
fn luminance([blue, green, red]: [u8; 3]) -> u32 {
    (u32::from(red) * 54 + u32::from(green) * 183 + u32::from(blue) * 19) / 256
}

fn frozen_color(pixels: &[u8], (w, h): (i32, i32), (x, y): (i32, i32)) -> Option<[u8; 3]> {
    if !(0..w).contains(&x) || !(0..h).contains(&y) { return None; }
    let start = (y as usize * w as usize + x as usize) * 4;
    Some(pixels[start..start + 3].try_into().unwrap())
}

unsafe fn draw_pointer(state: &Overlay, (x, y): (i32, i32)) {
    let pixel = frozen_color(state.desktop.pixels(), (state.w, state.h), (x, y)).unwrap_or_default();
    let color = if luminance(pixel) < 128 { 0x00e1e1e1 } else { 0x003a393b };
    let brush = CreateSolidBrush(color);
    FillRect(state.back.dc, &RECT { left: x, top: y - POINTER_RADIUS, right: x + 1, bottom: y + POINTER_RADIUS + 1 }, brush);
    FillRect(state.back.dc, &RECT { left: x - POINTER_RADIUS, top: y, right: x + POINTER_RADIUS + 1, bottom: y + 1 }, brush);
    DeleteObject(brush);
}

/// Rasterize the lens boundary with subpixel coverage while sampling the desktop with nearest neighbor.
unsafe fn draw_magnifier(state: &Overlay, lens: Lens, rect: RECT, cursor: (i32, i32), clip: RECT) {
    let Some(area) = intersect(clip, rect) else { return; };
    let desktop = state.desktop.pixels();
    let back = std::slice::from_raw_parts_mut(state.back.bits, state.back.len);
    let size = (state.w, state.h);
    let mut cache = state.lens_raster.borrow_mut();
    if cache.as_ref().is_none_or(|entry| entry.lens != lens) {
        *cache = Some(LensRaster::new(lens));
    }
    let raster = cache.as_mut().expect("the lens raster was initialized");
    raster.update(desktop, size, cursor);

    let (cx, cy) = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
    let surrounding = [(rect.left - 1, cy), (rect.right, cy), (cx, rect.top - 1), (cx, rect.bottom)]
        .into_iter().filter_map(|point| frozen_color(desktop, size, point)).map(luminance);
    let (brightness, count) = surrounding.fold((0u32, 0u32), |(sum, count), next| (sum + next, count + 1));
    let ring = if brightness < 128 * count.max(1) { [232, 230, 232] } else { [89, 84, 87] };
    let left = (area.left - rect.left) as usize;
    let right = (area.right - rect.left) as usize;
    let width = lens.width as usize;

    for y in area.top..area.bottom {
        let y_in_lens = (y - rect.top) as usize;
        let row = &raster.rows[y_in_lens];
        let samples = &raster.pixels[y_in_lens * width..(y_in_lens + 1) * width];
        let base = (y as usize * state.w as usize + rect.left as usize) * 4;
        let start = row.interior.start.max(left);
        let end = row.interior.end.min(right);
        if start < end {
            back[base + start * 4..base + end * 4].copy_from_slice(samples[start..end].as_flattened());
        }
        for edge in row.edges.iter().filter(|edge| (left..right).contains(&edge.x)) {
            let pixel = &mut back[base + edge.x * 4..][..4];
            let sample = samples[edge.x];
            let border = edge.coverage - edge.inner;
            for channel in 0..3 {
                pixel[channel] = (f32::from(sample[channel]) * edge.inner + ring[channel] as f32 * border
                    + f32::from(pixel[channel]) * (1.0 - edge.coverage)).round() as u8;
            }
            pixel[3] = 255;
        }
    }
}
unsafe fn draw_measurements(dc:HDC,rect:RECT,w:i32,h:i32) {
    let saved=SaveDC(dc);
    let name:Vec<u16>="Segoe UI\0".encode_utf16().collect();
    let font=CreateFontW(-14,0,0,0,500,0,0,0,DEFAULT_CHARSET as u32,0,0,ANTIALIASED_QUALITY as u32,0,name.as_ptr());
    let background = CreateSolidBrush(0x00312628);
    SelectObject(dc,font); SelectObject(dc,background); SelectObject(dc,GetStockObject(NULL_PEN));
    SetBkMode(dc, TRANSPARENT as i32); SetTextColor(dc,0x00f7eef1);
    let badge = |x, y, size: SIZE, digits: &[u16]| {
        RoundRect(dc, x - 2, y - 1, x + size.cx + 2, y + size.cy + 1, 4, 4);
        TextOutW(dc, x, y, digits.as_ptr(), digits.len() as i32);
    };
    let width:Vec<u16>=(rect.right-rect.left).to_string().encode_utf16().collect();
    let height:Vec<u16>=(rect.bottom-rect.top).to_string().encode_utf16().collect();
    let mut size:SIZE=std::mem::zeroed();
    GetTextExtentPoint32W(dc,width.as_ptr(),width.len() as i32,&mut size);
    let tx=((rect.left+rect.right-size.cx)/2).clamp(2,(w-size.cx-2).max(2));
    let ty=if rect.top>=size.cy+5 { rect.top-size.cy-5 } else { rect.top+5 };
    badge(tx,ty,size,&width);
    GetTextExtentPoint32W(dc,height.as_ptr(),height.len() as i32,&mut size);
    let tx=(if rect.left>=size.cx+8 { rect.left-size.cx-8 } else { rect.left+6 }).clamp(2,(w-size.cx-2).max(2));
    let ty=((rect.top+rect.bottom-size.cy)/2).clamp(1,(h-size.cy-1).max(1));
    badge(tx,ty,size,&height);
    RestoreDC(dc,saved); DeleteObject(background); DeleteObject(font);
}
/// Repaints only `clip`; every pixel outside it is left untouched in both the back buffer and `dc`.
unsafe fn render(state: &Overlay, dc: HDC, clip: RECT) {
    let back=state.back.dc; let (cw,ch)=(clip.right-clip.left,clip.bottom-clip.top);
    if cw<=0 || ch<=0 { return; }
    let outer=SaveDC(back); IntersectClipRect(back,clip.left,clip.top,clip.right,clip.bottom);
    BitBlt(back,clip.left,clip.top,cw,ch,state.desktop.dc,clip.left,clip.top,SRCCOPY);
    let pointer = state.pointer();
    let cursor = pointer.clamped_cursor(state.w, state.h);
    let selected = pointer.selection(state.w, state.h);
    let selected_area = selected.and_then(|rect| intersect(rect, clip));
    let lens = pointer.lens.filter(|_| !state.choosing).map(|lens| (lens, lens.rect(cursor, state.w, state.h)))
        .filter(|(_, rect)| intersect(clip, *rect).is_some());
    let guides = pointer.guides && !state.choosing;
    if selected_area.is_some() || lens.is_some() || guides {
        GdiFlush(); // Complete the base blit before writing directly into the DIB.
    }
    if let (Some(rect), Some(area)) = (selected, selected_area) {
        if state.selection_color.opacity != 0 {
            let stride=state.w as usize*4; let pixels=std::slice::from_raw_parts_mut(state.back.bits,state.back.len);
            for row in area.top as usize..area.bottom as usize { tint(&mut pixels[row*stride+area.left as usize*4..row*stride+area.right as usize*4], state.selection_color); }
        }
        draw_selection_border(state, rect, clip);
    }
    if state.choosing {
        BitBlt(dc,clip.left,clip.top,cw,ch,back,clip.left,clip.top,SRCCOPY);
        RestoreDC(back,outer); return;
    }
    if guides {
        draw_guides(state, cursor, clip);
    }
    if let Some((lens, rect)) = lens {
        draw_magnifier(state, lens, rect, cursor, clip);
    }
    if let Some(rect)=pointer.measured_selection(state.w,state.h) {
        if label_boxes(rect).into_iter().any(|label|intersect(label,clip).is_some()) { draw_measurements(back,rect,state.w,state.h); }
    }
    let cursor_rect = pointer_bounds(cursor);
    if intersect(clip, cursor_rect).is_some() {
        draw_pointer(state, cursor);
    }
    RestoreDC(back,outer);
    if dc!=back { BitBlt(dc,clip.left,clip.top,cw,ch,back,clip.left,clip.top,SRCCOPY); }
}
/// Moves the pointer state and invalidates only the pixels that change.
unsafe fn invalidate_pointer(hwnd: HWND, state: &Overlay, before: Pointer) {
    for rect in damage(state.w, state.h, before, state.pointer()) { InvalidateRect(hwnd, &rect, 0); }
}
unsafe fn update(hwnd:HWND,state:&mut Overlay,cursor:(i32,i32),anchor:Option<(i32,i32)>) {
    let before = state.pointer();
    state.cursor = cursor;
    state.anchor = anchor;
    invalidate_pointer(hwnd, state, before);
}
/// The pending update region as separate rectangles; its bounding box would span both sides of a drag.
unsafe fn update_rects(hwnd:HWND)->Vec<RECT> {
    let region=CreateRectRgn(0,0,0,0); let mut rects=Vec::new();
    if GetUpdateRgn(hwnd,region,0)>NULLREGION {
        let size=GetRegionData(region,0,null_mut()); let header=std::mem::size_of::<RGNDATAHEADER>()/std::mem::size_of::<RECT>();
        let mut buffer=vec![RECT { left:0,top:0,right:0,bottom:0 };(size as usize).div_ceil(std::mem::size_of::<RECT>())];
        if size>0 && GetRegionData(region,size,buffer.as_mut_ptr().cast())==size {
            let count=(*buffer.as_ptr().cast::<RGNDATAHEADER>()).nCount as usize;
            rects.extend_from_slice(&buffer[header..(header+count).min(buffer.len())]);
        }
    }
    DeleteObject(region); rects
}
unsafe extern "system" fn procedure(hwnd: HWND, message:u32, wp:usize, lp:isize)->isize {
    if message==WM_NCCREATE {
        let create=&*(lp as *const CREATESTRUCTW); SetWindowLongPtrW(hwnd,GWLP_USERDATA,create.lpCreateParams as isize);
    }
    let ptr=GetWindowLongPtrW(hwnd,GWLP_USERDATA) as *mut Overlay;
    if ptr.is_null() { return DefWindowProcW(hwnd,message,wp,lp); }
    let point=|| ((lp as i16) as i32,((lp>>16) as i16) as i32);
    match message {
        WM_MEASUREITEM => {
            let item=&mut *(lp as *mut MEASUREITEMSTRUCT);
            if item.CtlType!=ODT_MENU { return DefWindowProcW(hwnd,message,wp,lp); }
            item.itemWidth=(164.0*(*ptr).menu_scale).round() as u32;
            item.itemHeight=(40.0*(*ptr).menu_scale).round() as u32; 1
        },
        WM_DRAWITEM => {
            let item=&*(lp as *const DRAWITEMSTRUCT);
            if item.CtlType!=ODT_MENU { return DefWindowProcW(hwnd,message,wp,lp); }
            draw_action(item.hDC,item.rcItem,item.itemID,item.itemState & ODS_SELECTED!=0,(*ptr).swedish,(*ptr).dark,(*ptr).menu_scale); 1
        },
        WM_MENUCHAR => {
            let key=char::from_u32((wp & 0xffff) as u32).unwrap_or(' ').to_ascii_lowercase();
            let keys=if (*ptr).swedish { ['k','r'] } else { ['c','e'] };
            keys.iter().position(|candidate| *candidate==key).map(|index| ((MNC_EXECUTE as isize)<<16) | index as isize).unwrap_or(0)
        },
        WM_ERASEBKGND => 1,
        WM_SETCURSOR if !(*ptr).choosing && (lp as u16) == HTCLIENT as u16 => { SetCursor(null_mut()); 1 },
        WM_PAINT => {
            let rects=update_rects(hwnd); let mut paint: PAINTSTRUCT=std::mem::zeroed(); let dc=BeginPaint(hwnd,&mut paint);
            if rects.is_empty() { render(&*ptr,dc,paint.rcPaint); } else { for rect in coalesce(rects) { render(&*ptr,dc,rect); } }
            EndPaint(hwnd,&paint); 0
        },
        WM_MOUSEMOVE => { if !(*ptr).choosing && (*ptr).cursor!=point() { update(hwnd,&mut *ptr,point(),(*ptr).anchor); } 0 },
        WM_LBUTTONDOWN => { if !(*ptr).choosing { let p=point(); update(hwnd,&mut *ptr,p,Some(p)); SetCapture(hwnd); } 0 },
        WM_LBUTTONUP => {
            if (*ptr).choosing { return 0; }
            let before = (*ptr).pointer();
            (*ptr).cursor=point(); (*ptr).result=(*ptr).pointer().selection((*ptr).w,(*ptr).h);
            let selected=(*ptr).result.is_some(); ReleaseCapture();
            if selected {
                if (*ptr).choose {
                    (*ptr).choosing=true;
                    SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
                    InvalidateRect(hwnd,std::ptr::null(),0); UpdateWindow(hwnd);
                    (*ptr).action=choose_action(hwnd,(*ptr).cursor,&mut *ptr);
                    if CANCEL.load(Ordering::SeqCst) { (*ptr).result=None; }
                }
                (*ptr).closing=true; DestroyWindow(hwnd);
            } else { (*ptr).anchor=None; invalidate_pointer(hwnd, &*ptr, before); }
            0
        },
        WM_TIMER if (*ptr).choosing && CANCEL.load(Ordering::SeqCst) => { EndMenu(); 0 },
        WM_KEYDOWN if wp==27 => { (*ptr).closing=true; DestroyWindow(hwnd); 0 },
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP if wp == VK_CONTROL as usize => {
            let state = &mut *ptr;
            if !state.choosing && state.uses_ctrl() {
                let held = GetKeyState(VK_CONTROL as i32) < 0;
                if state.ctrl_held != held {
                    let before = state.pointer();
                    state.ctrl_held = held;
                    invalidate_pointer(hwnd, state, before);
                }
            }
            0
        },
        WM_RBUTTONDOWN|WM_CLOSE => { (*ptr).closing=true; DestroyWindow(hwnd); 0 },
        WM_ACTIVATE if wp & 0xffff == WA_INACTIVE as usize && !(*ptr).closing => { (*ptr).closing=true; (*ptr).restore_focus=false; DestroyWindow(hwnd); 0 },
        WM_DESTROY => { if GetCursor().is_null() { SetCursor(LoadCursorW(null_mut(), IDC_ARROW)); } PostQuitMessage(0); 0 },
        _ => DefWindowProcW(hwnd,message,wp,lp),
    }
}
fn menu_action(command: i32) -> Option<bool> { match command { 1 => Some(false), 2 => Some(true), _ => None } }
unsafe fn action_menu(swedish: bool) -> HMENU {
    let menu=CreatePopupMenu(); if menu.is_null() { return menu; }
    for (id,label) in [(1,if swedish { "&Kopiera" } else { "&Copy" }), (2,if swedish { "&Redigera" } else { "&Edit" })] {
        let text:Vec<u16>=label.encode_utf16().chain(Some(0)).collect(); AppendMenuW(menu,MF_STRING,id,text.as_ptr());
        // Keep the native string for accessibility while drawing the icon and label ourselves.
        let info=MENUITEMINFOW { cbSize:std::mem::size_of::<MENUITEMINFOW>() as u32,fMask:MIIM_FTYPE,fType:MFT_OWNERDRAW,..std::mem::zeroed() };
        SetMenuItemInfoW(menu,id as u32,0,&info);
    }
    SetMenuDefaultItem(menu,1,0);
    menu
}
// Compact action rows, using the same Segoe UI and cyan tokens as the editor.
unsafe fn draw_action(dc:HDC,rect:RECT,id:u32,selected:bool,swedish:bool,dark:bool,scale:f64) {
    let saved=SaveDC(dc); let px=|n:f64|(n*scale).round() as i32;
    let surface=if dark { 0x002b2224 } else { 0x00ffffff };
    let accent=if dark { 0x00f1c959 } else { 0x00956d00 };
    let ink=if selected { accent } else if dark { 0x00f7eef1 } else { 0x00312628 };
    let brush=CreateSolidBrush(surface); FillRect(dc,&rect,brush); DeleteObject(brush);
    if selected {
        let brush=CreateSolidBrush(if dark { 0x004b3b15 } else { 0x00fcf4e0 });
        let old=SelectObject(dc,brush); let pen=SelectObject(dc,GetStockObject(NULL_PEN));
        RoundRect(dc,rect.left+px(3.0),rect.top+px(2.0),rect.right-px(3.0),rect.bottom-px(2.0),px(10.0),px(10.0));
        SelectObject(dc,pen); SelectObject(dc,old); DeleteObject(brush);
    }
    let pen=CreatePen(PS_SOLID,px(1.5).max(1),accent); let old_pen=SelectObject(dc,pen); let old_brush=SelectObject(dc,GetStockObject(NULL_BRUSH));
    let x=rect.left+px(14.0); let y=rect.top+(rect.bottom-rect.top-px(18.0))/2;
    if id==1 {
        RoundRect(dc,x+px(5.0),y+px(5.0),x+px(17.0),y+px(17.0),px(3.0),px(3.0));
        MoveToEx(dc,x+px(11.0),y+px(1.0),null_mut()); LineTo(dc,x+px(1.0),y+px(1.0)); LineTo(dc,x+px(1.0),y+px(11.0));
    } else {
        let points=[POINT{x:x+px(2.0),y:y+px(12.0)},POINT{x:x+px(12.0),y:y+px(2.0)},POINT{x:x+px(16.0),y:y+px(6.0)},POINT{x:x+px(6.0),y:y+px(16.0)},POINT{x:x+px(1.0),y:y+px(17.0)},POINT{x:x+px(2.0),y:y+px(12.0)}];
        Polyline(dc,points.as_ptr(),points.len() as i32);
        MoveToEx(dc,x+px(10.0),y+px(4.0),null_mut()); LineTo(dc,x+px(14.0),y+px(8.0));
    }
    SelectObject(dc,old_pen); SelectObject(dc,old_brush); DeleteObject(pen);
    let name:Vec<u16>="Segoe UI\0".encode_utf16().collect();
    let font=CreateFontW(-px(13.0),0,0,0,500,0,0,0,DEFAULT_CHARSET as u32,0,0,ANTIALIASED_QUALITY as u32,0,name.as_ptr());
    let old=SelectObject(dc,font); SetBkMode(dc,TRANSPARENT as i32); SetTextColor(dc,ink);
    let label=match (id,swedish) { (1,true)=>"&Kopiera",(1,false)=>"&Copy",(_,true)=>"&Redigera",_=>"&Edit" };
    let text:Vec<u16>=label.encode_utf16().collect(); let mut text_rect=RECT{left:rect.left+px(44.0),right:rect.right-px(12.0),..rect};
    DrawTextW(dc,text.as_ptr(),text.len() as i32,&mut text_rect,DT_SINGLELINE|DT_VCENTER);
    SelectObject(dc,old); DeleteObject(font); RestoreDC(dc,saved);
}
unsafe fn choose_action(hwnd: HWND, point: (i32,i32), state: &mut Overlay) -> Option<bool> {
    let menu=action_menu(state.swedish); if menu.is_null() { return None; }
    let mut screen=POINT { x:point.0,y:point.1 }; ClientToScreen(hwnd,&mut screen);
    let mut dpi_x=96; let mut dpi_y=96;
    let monitor=MonitorFromPoint(screen,MONITOR_DEFAULTTONEAREST);
    let _=GetDpiForMonitor(monitor,MDT_EFFECTIVE_DPI,&mut dpi_x,&mut dpi_y);
    state.menu_scale=dpi_x as f64/96.0;
    let brush=CreateSolidBrush(if state.dark { 0x002b2224 } else { 0x00ffffff });
    let info=MENUINFO { cbSize:std::mem::size_of::<MENUINFO>() as u32,fMask:MIM_BACKGROUND|MIM_STYLE,hbrBack:brush,dwStyle:MNS_NOCHECK,..std::mem::zeroed() };
    SetMenuInfo(menu,&info);
    // Native popup placement, keyboard navigation and cancellation remain in Windows.
    SetTimer(hwnd,77,100,None);
    let command=TrackPopupMenuEx(menu,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON,screen.x,screen.y,hwnd,std::ptr::null());
    KillTimer(hwnd,77); DestroyMenu(menu); DeleteObject(brush); menu_action(command)
}
unsafe fn dispatch_capture_message(hwnd:HWND,state:*mut Overlay,message:&MSG) {
    if message.message==CANCEL_CAPTURE {
        (*state).result=None; (*state).closing=true; DestroyWindow(hwnd);
    } else { TranslateMessage(message); DispatchMessageW(message); }
}
unsafe fn capture(app: &tauri::AppHandle, mode: CaptureMode)->Result<(),String> {
    let id=windows_sys::Win32::System::Threading::GetCurrentThreadId();
    let mut queued:MSG=std::mem::zeroed(); PeekMessageW(&mut queued,null_mut(),0,0,PM_NOREMOVE);
    THREAD.store(id,Ordering::SeqCst);
    struct ThreadScope;
    impl Drop for ThreadScope { fn drop(&mut self) { THREAD.store(0,Ordering::SeqCst); } }
    let _thread=ThreadScope;
    let previous_dpi=SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    struct Dpi(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);
    impl Drop for Dpi { fn drop(&mut self) { unsafe { if !self.0.is_null() { SetThreadDpiAwarenessContext(self.0); } } } }
    let _dpi=Dpi(previous_dpi);
    let source_path=crate::source_app::capture_path(); let foreground=GetForegroundWindow();
    let x=GetSystemMetrics(SM_XVIRTUALSCREEN); let y=GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w=GetSystemMetrics(SM_CXVIRTUALSCREEN); let h=GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if w<31 || h<31 || (w as i64)*(h as i64)>64_000_000 { return Err("Couldn't capture the screen area.".into()); }
    let mut info:BITMAPINFO=std::mem::zeroed(); info.bmiHeader=BITMAPINFOHEADER { biSize:std::mem::size_of::<BITMAPINFOHEADER>() as u32,biWidth:w,biHeight:-h,biPlanes:1,biBitCount:32,biCompression:BI_RGB,..std::mem::zeroed() };
    let screen=GetDC(null_mut()); if screen.is_null() { return Err("The screen is not available.".into()); }
    let (Some(desktop),Some(back))=(Surface::new(screen,&info),Surface::new(screen,&info)) else { ReleaseDC(null_mut(),screen); return Err("Couldn't create the screenshot.".into()); };
    let success=BitBlt(desktop.dc,0,0,w,h,screen,x,y,SRCCOPY|CAPTUREBLT); ReleaseDC(null_mut(),screen);
    if success==0 { return Err("Windows couldn't read the screenshot.".into()); }
    GdiFlush(); // Complete the desktop blit before its DIB memory is read for the final crop.
    let settings=app.state::<crate::RuntimeState>().library.lock().map_err(|_|crate::lock_error())?.settings.clone();
    let behavior = match mode {
        CaptureMode::Image => settings.capture_behavior.as_deref().unwrap_or(if settings.edit_after_capture { "edit" } else { "copy" }),
        CaptureMode::Text => "copy",
    };
    let guide_visibility = settings.capture_guides.unwrap_or(match settings.capture_magnifier {
        CaptureVisibility::HoldCtrl => CaptureVisibility::HoldCtrl,
        _ => CaptureVisibility::Off,
    });
    let mut state=Box::new(Overlay { w,h,desktop,back,closing:false,restore_focus:true,cursor:(w/2,h/2),anchor:None,result:None,choose:behavior=="choose",choosing:false,swedish:settings.language=="sv",dark:settings.theme=="dark" || (settings.theme=="system" && app.get_webview_window("main").is_some_and(|w|w.theme().ok()==Some(tauri::Theme::Dark))),menu_scale:1.0,action:Some(behavior=="edit"),magnifier:settings.capture_magnifier,guides:guide_visibility,selection_color:selection_tint(settings.capture_selection_color, settings.capture_custom_color.as_deref(), settings.capture_selection_opacity),show_dimensions:settings.capture_show_dimensions,lens:Lens::new(settings.magnifier_size, settings.magnifier_shape, settings.magnifier_scale),lens_raster:RefCell::new(None),ctrl_held:false });
    let mut cursor:POINT=std::mem::zeroed(); GetCursorPos(&mut cursor); state.cursor=(cursor.x-x,cursor.y-y);
    let class:Vec<u16>="CopyloomCaptureOverlay\0".encode_utf16().collect(); let instance=GetModuleHandleW(std::ptr::null());
    let window_class=WNDCLASSW { lpfnWndProc:Some(procedure),hInstance:instance,lpszClassName:class.as_ptr(),hCursor:LoadCursorW(null_mut(),IDC_CROSS),..std::mem::zeroed() };
    RegisterClassW(&window_class);
    let hwnd=CreateWindowExW(WS_EX_TOPMOST|WS_EX_TOOLWINDOW,class.as_ptr(),class.as_ptr(),WS_POPUP,x,y,w,h,null_mut(),null_mut(),instance,(&mut *state as *mut Overlay).cast());
    if hwnd.is_null() { return Err("Couldn't open the area selection.".into()); }
    if CANCEL.load(Ordering::SeqCst) { state.closing=true; DestroyWindow(hwnd); return Ok(()); }
    ShowWindow(hwnd,SW_SHOW); SetForegroundWindow(hwnd); SetFocus(hwnd);
    if WindowFromPoint(cursor) == hwnd { SetCursor(null_mut()); }
    if state.uses_ctrl() && GetAsyncKeyState(VK_CONTROL as i32) < 0 {
        let before = state.pointer();
        state.ctrl_held = true;
        invalidate_pointer(hwnd, &state, before);
    }
    let mut message:MSG=std::mem::zeroed(); loop {
        let status=GetMessageW(&mut message,null_mut(),0,0);
        if status<=0 { if IsWindow(hwnd)!=0 { state.closing=true; DestroyWindow(hwnd); } if status<0 { return Err("The area selection couldn't continue.".into()); } break; }
        dispatch_capture_message(hwnd,&mut *state,&message);
    }
    THREAD.store(0,Ordering::SeqCst);
    if state.restore_focus && IsWindow(foreground)!=0 { SetForegroundWindow(foreground); }
    let Some(rect)=state.result else { return Ok(()); };
    let width=(rect.right-rect.left) as usize; let height=(rect.bottom-rect.top) as usize;
    if width*height*4>crate::library::MAX_IMAGE_RGBA_BYTES { return Err("The area is too large. Choose a smaller area (64 megapixels at most).".into()); }
    let mut rgba=Vec::with_capacity(width*height*4); let pixels=state.desktop.pixels();
    for row in rect.top..rect.bottom { for col in rect.left..rect.right { let i=(row as usize*w as usize+col as usize)*4; rgba.extend_from_slice(&[pixels[i+2],pixels[i+1],pixels[i],255]); } }
    let action=state.action;
    drop(state); // Free full desktop buffers before encoding / storing the selected area.
    if mode == CaptureMode::Text {
        let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
            .ok_or("Couldn't capture the screen area.")?;
        return crate::ocr::copy_text(&crate::ocr::recognize_image(image)?);
    }
    let png=crate::platform::encode_png(&arboard::ImageData {width,height,bytes:std::borrow::Cow::Borrowed(&rgba)})?;
    let mut clip=crate::library::Clip::captured(crate::platform::png_content(&png)?); clip.source_app=source_path.as_deref().and_then(crate::source_app::from_path);
    if settings.language != "sv" { clip.title="Copied image".into(); }
    let content=clip.content.clone(); let id=clip.id.clone();
    // Paused collection keeps screenshots out of the history too; the image still reaches the clipboard.
    let paused=app.state::<crate::RuntimeState>().library.lock().map_err(|_|crate::lock_error())?.paused;
    if !paused { crate::apply_core(app,crate::library::Action::AddClip{clip},false)?; }
    // The editor opens a stored clip, so a paused edit becomes a copy, with a word on why.
    if paused && action==Some(true) { let _=app.emit("runtime:error","Collection is paused. The screenshot was copied but not saved, so it cannot be edited."); }
    let action=if paused { action.map(|_|false) } else { action };
    if action.is_some() {
        *app.state::<crate::RuntimeState>().last_content.lock().map_err(|_|"Couldn't update the clipboard.")?=Some((content, None));
        crate::platform::write_image(&png,width,height,&rgba)?; // Reuse the encoded PNG and captured pixels.
    }
    let _=app.emit("capture:completed",());
    if action==Some(true) { crate::editor::open(app,id,true)?; }
    Ok(())
}
#[cfg(test)] mod tests {
    use super::*;
    #[test]
    fn styled_capture_actions_render_at_normal_and_high_dpi() { unsafe {
        for (swedish,dark,scale,name) in [(false,false,1.0,"light-en"),(true,true,2.0,"dark-sv-200")] {
            let w=(164.0*scale) as i32; let h=(80.0*scale) as i32;
            let mut info:BITMAPINFO=std::mem::zeroed(); info.bmiHeader=BITMAPINFOHEADER{biSize:std::mem::size_of::<BITMAPINFOHEADER>() as u32,biWidth:w,biHeight:-h,biPlanes:1,biBitCount:32,biCompression:BI_RGB,..std::mem::zeroed()};
            let screen=GetDC(null_mut()); let surface=Surface::new(screen,&info).unwrap(); ReleaseDC(null_mut(),screen);
            draw_action(surface.dc,RECT{left:0,top:0,right:w,bottom:h/2},1,true,swedish,dark,scale);
            draw_action(surface.dc,RECT{left:0,top:h/2,right:w,bottom:h},2,false,swedish,dark,scale);
            assert_eq!(GetPixel(surface.dc,w-12,h/4),if dark { 0x004b3b15 } else { 0x00fcf4e0 });
            GdiFlush(); let mut rgba=surface.pixels().to_vec();
            for pixel in rgba.chunks_exact_mut(4) { pixel.swap(0,2); pixel[3]=255; }
            let path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join(format!(".impeccable/review/capture-actions-{name}.png"));
            image::RgbaImage::from_raw(w as u32,h as u32,rgba).unwrap().save_with_format(path,image::ImageFormat::Png).unwrap();
        }
    } }
    #[test]
    fn capture_menu_has_two_localized_actions_and_cancel_keeps_clipboard_untouched() { unsafe {
        for (swedish, expected) in [(false, ["&Copy", "&Edit"]), (true, ["&Kopiera", "&Redigera"])] {
            let menu=action_menu(swedish); assert!(!menu.is_null());
            assert_eq!(GetMenuItemCount(menu),2); assert_eq!(GetMenuDefaultItem(menu,0,0),1);
            for (position, label) in expected.iter().enumerate() {
                let mut text=[0u16;32]; let len=GetMenuStringW(menu,position as u32,text.as_mut_ptr(),32,MF_BYPOSITION);
                assert_eq!(String::from_utf16_lossy(&text[..len as usize]),*label);
            }
            DestroyMenu(menu);
        }
        assert_eq!(menu_action(1),Some(false)); assert_eq!(menu_action(2),Some(true)); assert_eq!(menu_action(0),None);
    } }
    #[test] fn selection_tint_is_linear_and_in_place() {
        let mut pixels=vec![200;3840*2160*4]; let start=std::time::Instant::now(); tint(&mut pixels, selection_tint(CaptureSelectionColor::Blue, None, None));
        println!("4K selection tint: {:?}",start.elapsed());
        assert_eq!(&pixels[..4],&[203,196,176,255]); assert!(pixels.chunks_exact(4).all(|p|p==[203,196,176,255]));
        let mut green = [200; 4];
        tint(&mut green, selection_tint(CaptureSelectionColor::Green, None, None));
        assert_eq!(green, [188, 200, 185, 255]);
        let mut custom = [0; 4];
        tint(&mut custom, selection_tint(CaptureSelectionColor::Custom, Some("#e01070"), None));
        assert_eq!(custom, [61, 8, 123, 255]);
        let mut white = [255; 4];
        tint(&mut white, selection_tint(CaptureSelectionColor::Custom, Some("#262626"), Some(0)));
        assert_eq!(white, [255; 4]);
        tint(&mut white, selection_tint(CaptureSelectionColor::Custom, Some("#262626"), None));
        assert_eq!(white, [135, 135, 135, 255]);
        tint(&mut white, selection_tint(CaptureSelectionColor::Custom, Some("#262626"), Some(100)));
        assert_eq!(white, [38, 38, 38, 255]);
    }
    #[test] fn rectangle_subtraction_covers_exactly_the_difference() {
        let r=|l,t,r,b|RECT { left:l,top:t,right:r,bottom:b };
        let area=|rects:&[RECT]|rects.iter().map(|x|(x.right-x.left)*(x.bottom-x.top)).sum::<i32>();
        assert_eq!(area(&subtract(r(0,0,100,100),r(0,0,90,95))),100*100-90*95);
        assert_eq!(area(&subtract(r(0,0,100,100),r(200,200,300,300))),100*100);
        assert!(subtract(r(10,10,20,20),r(0,0,100,100)).is_empty());
        assert_eq!(area(&subtract(r(0,0,100,100),r(40,40,60,60))),100*100-20*20);
        // Overlapping magnifier squares merge; the two sides of a large selection stay separate.
        assert_eq!(coalesce(vec![r(0,0,248,248),r(1,1,249,249),r(1,0,249,1)]).len(),1);
        assert_eq!(coalesce(vec![r(197,197,203,1903),r(2997,197,3003,1903)]).len(),2);
    }
    #[test] fn reversed_and_outside_drags_are_clamped() { let r=selection((400,300),(-20,10),300,200).unwrap(); assert_eq!((r.left,r.top,r.right,r.bottom),(0,10,300,200)); assert!(selection((10,10),(10,100),200,200).is_none()); }
    #[test] fn frozen_pixels_and_magnifier_use_top_left_coordinates() { unsafe {
        let w=500; let h=500;
        let mut info:BITMAPINFO=std::mem::zeroed(); info.bmiHeader=BITMAPINFOHEADER{biSize:std::mem::size_of::<BITMAPINFOHEADER>() as u32,biWidth:w,biHeight:-h,biPlanes:1,biBitCount:32,biCompression:BI_RGB,..std::mem::zeroed()};
        let screen=GetDC(null_mut()); let (desktop,back)=(Surface::new(screen,&info).unwrap(),Surface::new(screen,&info).unwrap()); ReleaseDC(null_mut(),screen);
        let mut pixels=Vec::new(); for y in 0..h { for x in 0..w { pixels.extend_from_slice(&[0,(y%256) as u8,(x%256) as u8,255]); } }
        std::slice::from_raw_parts_mut(desktop.bits,desktop.len).copy_from_slice(&pixels);
        let mut state=Overlay{w,h,desktop,back,closing:false,restore_focus:true,cursor:(120,120),anchor:Some((80,80)),result:None,choose:false,choosing:false,swedish:false,dark:false,menu_scale:1.0,action:Some(false),magnifier:CaptureVisibility::Always,guides:CaptureVisibility::Off,selection_color:selection_tint(CaptureSelectionColor::Blue, None, None),show_dimensions:true,lens:Lens::new(MagnifierSize::Medium, MagnifierShape::Round, None),lens_raster:RefCell::new(None),ctrl_held:false};
        render(&state,state.back.dc,RECT{left:0,top:0,right:w,bottom:h});
        // Red is x and green is y in the original synthetic desktop.
        assert_eq!(GetPixel(state.back.dc,100,90),88 | (99<<8) | (27<<16));
        assert_eq!(GetPixel(state.back.dc,30,30),30 | (30<<8)); // Unselected desktop is unchanged.
        let rect = state.lens.rect((120, 120), w, h);
        assert_eq!((rect.left, rect.top), (132, 132));
        let rect = state.lens.rect((490, 490), w, h);
        assert_eq!((rect.left, rect.top), (292, 292));
        assert_eq!(GetPixel(state.back.dc,132+60,132+72),115 | (117<<8));
        assert_eq!(GetPixel(state.back.dc,80,89),0x00f8f8f8); // The thin border is light over the dark desktop.
        assert_eq!(GetPixel(state.back.dc,79,89),79 | (89<<8));
        assert_eq!(GetPixel(state.back.dc,120,120),0x00e1e1e1); // The plus is centered on the exact pixel.
        let center = state.lens.rect((120,120),w,h);
        assert_eq!(GetPixel(state.back.dc,(center.left+center.right)/2,(center.top+center.bottom)/2),120 | (120<<8));
        assert_eq!(GetPixel(state.desktop.dc,100,90),100 | (90<<8)); // The frozen snapshot is never drawn on.
        // Moving the cursor only needs the damaged areas repainted.
        let before=state.pointer(); state.cursor=(122,121);
        for rect in damage(w,h,before,state.pointer()) { render(&state,state.back.dc,rect); }
        assert_eq!(GetPixel(state.back.dc,101,90),88 | (99<<8) | (27<<16));
        assert_eq!(GetPixel(state.back.dc,134+60,133+72),117 | (118<<8));
        assert_eq!(GetPixel(state.back.dc,450,450),(450%256) | ((450%256)<<8));
        state.guides = CaptureVisibility::Always;
        render(&state,state.back.dc,RECT{left:0,top:0,right:w,bottom:h});
        assert_eq!(GetPixel(state.back.dc,122,40),146 | (97<<8) | (73<<16));
        assert_eq!(GetPixel(state.back.dc,122,200),103 | (150<<8) | (30<<16));
        assert_eq!(GetPixel(state.back.dc,122,121),0x00e1e1e1);
        assert_eq!(GetPixel(state.back.dc,122,130),122 | (130<<8)); // The guide gap extends just beyond the plus.
        assert_eq!(GetPixel(state.back.dc,121,40),121 | (40<<8));
        assert_eq!(GetPixel(state.back.dc,123,40),123 | (40<<8));
        GdiFlush();
        let mut rgba=state.back.pixels().to_vec();
        for pixel in rgba.chunks_exact_mut(4) { pixel.swap(0,2); pixel[3]=255; }
        let preview=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join(".impeccable/review/capture-overlay-native.png");
        image::RgbaImage::from_raw(w as u32,h as u32,rgba).unwrap().save_with_format(preview,image::ImageFormat::Png).unwrap();
        let width_badge = (90..112).flat_map(|x| (50..80).map(move |y| (x, y)))
            .find(|&(x, y)| GetPixel(state.back.dc, x, y) == 0x00312628).expect("visible width badge");
        let before = state.pointer();
        state.show_dimensions = false;
        for rect in damage(w, h, before, state.pointer()) { render(&state, state.back.dc, rect); }
        let (badge_x, badge_y) = width_badge;
        assert_eq!(GetPixel(state.back.dc, badge_x, badge_y), GetPixel(state.desktop.dc, badge_x, badge_y));
        assert_eq!(GetPixel(state.back.dc,100,90),88 | (99<<8) | (27<<16));
        state.anchor = Some((80, 80));
        state.guides = CaptureVisibility::Off;
        for (shade, frame, border) in [(16, 0x00e8e6e8, 0x00f8f8f8), (240, 0x00595457, 0x006c6c6c)] {
            GdiFlush();
            std::slice::from_raw_parts_mut(state.desktop.bits, state.desktop.len).fill(shade);
            for (shape, width) in [(MagnifierShape::Round, 232), (MagnifierShape::RoundedRectangle, 278)] {
                state.lens = Lens::new(MagnifierSize::Medium, shape, Some(125));
                let lens = state.lens.rect(state.cursor, w, h);
                assert_eq!((lens.right - lens.left, lens.bottom - lens.top), (width, 232));
                render(&state, state.back.dc, RECT { left: 0, top: 0, right: w, bottom: h });
                assert_eq!(GetPixel(state.back.dc, 80, 90), border);
                let cx = (lens.left + lens.right) / 2;
                assert_eq!(GetPixel(state.back.dc, cx, lens.top), frame);
                assert_eq!(GetPixel(state.back.dc, cx, (lens.top + lens.bottom) / 2), u32::from(shade) * 0x010101);
            }
        }
        let class:Vec<u16>="CopyloomCaptureTest\0".encode_utf16().collect(); let instance=GetModuleHandleW(std::ptr::null());
        RegisterClassW(&WNDCLASSW{lpfnWndProc:Some(procedure),hInstance:instance,lpszClassName:class.as_ptr(),..std::mem::zeroed()});
        let create=|state:&mut Overlay|CreateWindowExW(WS_EX_TOOLWINDOW,class.as_ptr(),class.as_ptr(),WS_POPUP,0,0,w,h,null_mut(),null_mut(),instance,(state as *mut Overlay).cast());
        let hwnd=create(&mut state); assert!(!hwnd.is_null());
        SendMessageW(hwnd,WM_KEYDOWN,27,0); assert_eq!(IsWindow(hwnd),0); assert!(state.result.is_none());
        let mut message:MSG=std::mem::zeroed(); assert_eq!(GetMessageW(&mut message,null_mut(),0,0),0);
        state.closing=false; let hwnd=create(&mut state); assert!(!hwnd.is_null()); state.anchor=Some((100,90));
        SendMessageW(hwnd,WM_LBUTTONUP,0,(20<<16)|30);
        assert_eq!(IsWindow(hwnd),0); assert_eq!(GetMessageW(&mut message,null_mut(),0,0),0);
        let selected=state.result.unwrap(); assert_eq!((selected.left,selected.top,selected.right,selected.bottom),(30,20,100,90));
        state.closing=false; let hwnd=create(&mut state); assert!(!hwnd.is_null());
        let id=windows_sys::Win32::System::Threading::GetCurrentThreadId();
        assert_ne!(PostThreadMessageW(id,CANCEL_CAPTURE,0,0),0);
        assert!(GetMessageW(&mut message,null_mut(),0,0)>0);
        dispatch_capture_message(hwnd,&mut state,&message);
        assert_eq!(IsWindow(hwnd),0); assert!(state.result.is_none());
        assert_eq!(GetMessageW(&mut message,null_mut(),0,0),0);
    } }
    #[test] fn incremental_repaint_matches_full_render_for_every_drag_direction() { unsafe {
        let (w,h)=(520,400);
        let mut info:BITMAPINFO=std::mem::zeroed(); info.bmiHeader=BITMAPINFOHEADER{biSize:std::mem::size_of::<BITMAPINFOHEADER>() as u32,biWidth:w,biHeight:-h,biPlanes:1,biBitCount:32,biCompression:BI_RGB,..std::mem::zeroed()};
        let screen=GetDC(null_mut());
        let (desktop,back,incremental,full)=(Surface::new(screen,&info).unwrap(),Surface::new(screen,&info).unwrap(),Surface::new(screen,&info).unwrap(),Surface::new(screen,&info).unwrap());
        ReleaseDC(null_mut(),screen);
        let pixels=std::slice::from_raw_parts_mut(desktop.bits,desktop.len);
        for (i,pixel) in pixels.chunks_exact_mut(4).enumerate() { let (x,y)=(i%w as usize,i/w as usize); pixel.copy_from_slice(&[(x*7%256) as u8,(y*5%256) as u8,((x+y)%256) as u8,255]); }
        let all=RECT { left:0,top:0,right:w,bottom:h };
        let mut state=Overlay{w,h,desktop,back,closing:false,restore_focus:true,cursor:(260,200),anchor:None,result:None,choose:false,choosing:false,swedish:false,dark:false,menu_scale:1.0,action:Some(false),magnifier:CaptureVisibility::Always,guides:CaptureVisibility::Off,selection_color:selection_tint(CaptureSelectionColor::Blue, None, None),show_dimensions:true,lens:Lens::new(MagnifierSize::Medium, MagnifierShape::Round, None),lens_raster:RefCell::new(None),ctrl_held:false};
        let anchor=Some((260,200));
        // Hover, press, grow in each direction, cross the anchor, hug every screen edge, shrink to a sliver, jump.
        let steps=[((265,204),None),((260,200),anchor),((300,250),anchor),((420,330),anchor),((419,331),anchor),((200,120),anchor),((5,3),anchor),((0,399),anchor),
            ((519,0),anchor),((519,399),anchor),((261,201),anchor),((262,390),anchor),((40,210),anchor),((60,215),anchor),((500,190),anchor)];
        for (magnifier, guides) in [
            (CaptureVisibility::Always, CaptureVisibility::Off),
            (CaptureVisibility::HoldCtrl, CaptureVisibility::Always),
            (CaptureVisibility::Off, CaptureVisibility::HoldCtrl),
        ] {
            state.magnifier = magnifier;
            state.guides = guides;
            state.lens = Lens::new(MagnifierSize::Small, MagnifierShape::RoundedRectangle, Some(80));
            state.ctrl_held = false;
            render(&state, incremental.dc, all);
            let stationary = (state.cursor, state.anchor);
            for (index, (cursor, anchor)) in [stationary, stationary].into_iter().chain(steps).enumerate() {
                let before = state.pointer();
                state.cursor = cursor;
                state.anchor = anchor;
                state.ctrl_held = index == 0 || (3..12).contains(&index);
                let after = state.pointer();
                assert_eq!(after.guides, guides == CaptureVisibility::Always || (guides == CaptureVisibility::HoldCtrl && state.ctrl_held));
                assert_eq!(after.lens.is_some(), magnifier == CaptureVisibility::Always || (magnifier == CaptureVisibility::HoldCtrl && state.ctrl_held));
                for rect in coalesce(damage(w, h, before, after)) { render(&state, incremental.dc, rect); }
                render(&state, full.dc, all);
                GdiFlush();
                let first = incremental.pixels().chunks_exact(4).zip(full.pixels().chunks_exact(4)).position(|(a,b)|a!=b);
                assert!(first.is_none(), "{magnifier:?}, step {index}: first differing pixel at {:?}", first.map(|i|(i%w as usize,i/w as usize)));
            }
        }
        // 4K: a one-pixel drag of a 2800 x 1700 selection repaints edges, labels and magnifier, not the selection.
        let before = Pointer { cursor: (3000,1900), anchor: Some((200,200)), lens: Some(Lens::new(MagnifierSize::Large, MagnifierShape::RoundedRectangle, Some(150))), guides: false, show_dimensions: true };
        let after = Pointer { cursor: (3001,1901), ..before };
        let repainted:i32=damage(3840,2160,before,after).iter().map(|r|(r.right-r.left)*(r.bottom-r.top)).sum();
        assert!(repainted<2800*1700/10,"repainted {repainted} px");
    } }
}
