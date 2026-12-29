use crate::renderer::{RasterAsset, RenderedFrame};
use cocoa::appkit::{
    NSApp, NSApplication, NSApplicationActivationPolicyProhibited, NSBackingStoreBuffered,
    NSBorderlessWindowMask, NSImage, NSImageScaling, NSScreen, NSWindow,
    NSWindowCollectionBehavior,
};
use cocoa::base::{id, nil, BOOL, NO, YES};
use cocoa::foundation::{NSArray, NSAutoreleasePool, NSPoint, NSRect, NSSize, NSString};
use core_graphics::display::{CGWindowLevelForKey, kCGDesktopWindowLevelKey};
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};
use objc::{class, msg_send};
use std::collections::HashSet;
use std::ffi::c_void;

#[derive(Clone)]
struct MacosScreen {
    screen_id: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

struct ScreenSurface {
    screen_id: u32,
    window: id,
    image_view: id,
}

struct MacosSession {
    surfaces: Vec<ScreenSurface>,
}

pub struct MacosPresenter {
    session: Option<MacosSession>,
}

impl MacosPresenter {
    pub fn new() -> Self {
        Self { session: None }
    }

    pub fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        let session = self.ensure_session();
        session.present(frames)
    }

    pub fn clear(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.clear();
        }
    }

    pub fn pump(&mut self) -> Result<(), String> {
        if let Some(session) = self.session.as_mut() {
            session.pump();
        }
        Ok(())
    }

    fn ensure_session(&mut self) -> &mut MacosSession {
        if self.session.is_none() {
            self.session = Some(MacosSession::new());
        }

        self.session.as_mut().expect("session initialized")
    }
}

impl Drop for MacosPresenter {
    fn drop(&mut self) {
        self.clear();
    }
}

impl MacosSession {
    fn new() -> Self {
        unsafe {
            let _pool = NSAutoreleasePool::new(nil);
            let app = NSApp();
            let app = if app == nil {
                NSApplication::sharedApplication(nil)
            } else {
                app
            };
            app.setActivationPolicy_(NSApplicationActivationPolicyProhibited);
        }

        Self {
            surfaces: Vec::new(),
        }
    }

    fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        let screens = enumerate_screens()?;
        if screens.is_empty() {
            return Err("macOS presenter could not discover any screens.".to_string());
        }

        let assignments = assign_frames_to_screens(frames, &screens);
        let mut active_screen_ids = HashSet::new();

        for (screen, frame) in assignments {
            active_screen_ids.insert(screen.screen_id);
            let surface = self.ensure_surface(&screen)?;
            update_surface(surface, &screen, frame)?;
        }

        self.surfaces.retain_mut(|surface| {
            if active_screen_ids.contains(&surface.screen_id) {
                true
            } else {
                unsafe {
                    let _: () = msg_send![surface.window, orderOut: nil];
                    let _: () = msg_send![surface.window, close];
                }
                false
            }
        });

        self.pump();
        Ok(())
    }

    fn clear(&mut self) {
        for surface in self.surfaces.drain(..) {
            unsafe {
                let _: () = msg_send![surface.window, orderOut: nil];
                let _: () = msg_send![surface.window, close];
            }
        }
    }

    fn pump(&mut self) {
        unsafe {
            let app = NSApp();
            if app != nil {
                let _: () = msg_send![app, updateWindows];
            }
        }
    }

    fn ensure_surface(&mut self, screen: &MacosScreen) -> Result<&mut ScreenSurface, String> {
        if let Some(index) = self
            .surfaces
            .iter()
            .position(|surface| surface.screen_id == screen.screen_id)
        {
            return Ok(&mut self.surfaces[index]);
        }

        let surface = create_surface(screen)?;
        self.surfaces.push(surface);
        self.surfaces
            .last_mut()
            .ok_or_else(|| "macOS presenter failed to store created surface.".to_string())
    }
}

fn assign_frames_to_screens(
    frames: &[RenderedFrame],
    screens: &[MacosScreen],
) -> Vec<(MacosScreen, RenderedFrame)> {
    if frames.is_empty() || screens.is_empty() {
        return Vec::new();
    }

    let has_explicit_targets = frames.iter().any(frame_has_explicit_target);
    let mut assignments = Vec::new();
    let mut used_frame_indexes = HashSet::new();

    for screen in screens {
        if let Some(index) = find_best_screen_frame_match(frames, &used_frame_indexes, screen) {
            used_frame_indexes.insert(index);
            assignments.push((screen.clone(), frames[index].clone()));
        }
    }

    if has_explicit_targets {
        return assignments;
    }

    let mut next_fallback = 0usize;
    for screen in screens {
        if assignments
            .iter()
            .any(|(assigned_screen, _)| assigned_screen.screen_id == screen.screen_id)
        {
            continue;
        }

        let frame = frames
            .get(next_fallback)
            .cloned()
            .unwrap_or_else(|| frames[0].clone());
        assignments.push((screen.clone(), frame));
        next_fallback = (next_fallback + 1) % frames.len().max(1);
    }

    assignments
}

fn find_best_screen_frame_match(
    frames: &[RenderedFrame],
    used_frame_indexes: &HashSet<usize>,
    screen: &MacosScreen,
) -> Option<usize> {
    for (index, frame) in frames.iter().enumerate() {
        if used_frame_indexes.contains(&index) {
            continue;
        }

        if frame_targets_screen(frame, screen)
        {
            return Some(index);
        }
    }

    for (index, frame) in frames.iter().enumerate() {
        if used_frame_indexes.contains(&index) {
            continue;
        }

        if frame.output_x == Some(screen.x) && frame.output_y == Some(screen.y) {
            return Some(index);
        }
    }

    let unique_size = frames
        .iter()
        .filter(|frame| {
            frame.output_width == Some(screen.width) && frame.output_height == Some(screen.height)
        })
        .count()
        == 1;

    if unique_size {
        for (index, frame) in frames.iter().enumerate() {
            if used_frame_indexes.contains(&index) {
                continue;
            }

            if frame.output_width == Some(screen.width)
                && frame.output_height == Some(screen.height)
            {
                return Some(index);
            }
        }
    }

    None
}

fn frame_targets_screen(frame: &RenderedFrame, screen: &MacosScreen) -> bool {
    output_id_matches_screen(&frame.output_id, screen.screen_id)
        || frame
            .output_name
            .as_deref()
            .is_some_and(|name| output_id_matches_screen(name, screen.screen_id))
}

fn output_id_matches_screen(value: &str, screen_id: u32) -> bool {
    value.trim() == screen_id.to_string()
        || value
            .trim()
            .strip_prefix("display:")
            .is_some_and(|trimmed| trimmed == screen_id.to_string())
}

fn frame_has_explicit_target(frame: &RenderedFrame) -> bool {
    frame.output_id != "default"
        || frame.output_name.is_some()
        || frame.output_x.is_some()
        || frame.output_y.is_some()
        || frame.output_width.is_some()
        || frame.output_height.is_some()
}

fn create_surface(screen: &MacosScreen) -> Result<ScreenSurface, String> {
    unsafe {
        let _pool = NSAutoreleasePool::new(nil);
        let frame = NSRect::new(
            NSPoint::new(screen.x as f64, screen.y as f64),
            NSSize::new(screen.width as f64, screen.height as f64),
        );

        let window = NSWindow::alloc(nil).initWithContentRect_styleMask_backing_defer_(
            frame,
            NSBorderlessWindowMask,
            NSBackingStoreBuffered,
            NO,
        );
        if window == nil {
            return Err(format!(
                "Failed to create macOS wallpaper window for screen {}.",
                screen.screen_id
            ));
        }

        let image_view: id = msg_send![class!(NSImageView), alloc];
        let image_view: id = msg_send![image_view, initWithFrame: frame];
        if image_view == nil {
            let _: () = msg_send![window, close];
            return Err("Failed to create macOS wallpaper image view.".to_string());
        }

        let _: () = msg_send![image_view, setImageScaling: NSImageScaling::NSImageScaleAxesIndependently];
        let _: () = msg_send![window, setLevel: CGWindowLevelForKey(kCGDesktopWindowLevelKey)];
        let _: () = msg_send![window, setOpaque: YES];
        let _: () = msg_send![window, setIgnoresMouseEvents: YES];
        let behavior =
            NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorStationary;
        let _: () = msg_send![
            window,
            setCollectionBehavior: behavior
        ];
        let _: () = msg_send![window, setContentView: image_view];
        let _: () = msg_send![window, orderFrontRegardless];

        Ok(ScreenSurface {
            screen_id: screen.screen_id,
            window,
            image_view,
        })
    }
}

fn update_surface(
    surface: &ScreenSurface,
    screen: &MacosScreen,
    frame: RenderedFrame,
) -> Result<(), String> {
    let png_bytes = encode_raster_png(&frame.raster)?;

    unsafe {
        let _pool = NSAutoreleasePool::new(nil);
        let window_frame = NSRect::new(
            NSPoint::new(screen.x as f64, screen.y as f64),
            NSSize::new(screen.width as f64, screen.height as f64),
        );
        let image_size = NSSize::new(screen.width as f64, screen.height as f64);
        let image_rect = NSRect::new(NSPoint::new(0.0, 0.0), image_size);

        let bytes = png_bytes.as_ptr() as *const c_void;
        let data: id = msg_send![class!(NSData), dataWithBytes: bytes length: png_bytes.len()];
        if data == nil {
            return Err("Failed to allocate macOS image data.".to_string());
        }

        let image = NSImage::alloc(nil).initWithData_(data);
        if image == nil {
            return Err("Failed to create macOS NSImage from renderer output.".to_string());
        }

        let _: () = msg_send![image, setSize: image_size];
        let _: () = msg_send![surface.image_view, setFrame: image_rect];
        let _: () = msg_send![surface.image_view, setImage: image];
        let _: () = msg_send![surface.window, setFrame: window_frame display: YES];
        let _: () = msg_send![surface.window, orderFrontRegardless];
        let _: () = msg_send![surface.window, displayIfNeeded];
    }

    Ok(())
}

fn encode_raster_png(raster: &RasterAsset) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            &raster.data,
            raster.width,
            raster.height,
            ColorType::Rgba8.into(),
        )
        .map_err(|error| format!("Failed to encode macOS wallpaper raster: {error}"))?;
    Ok(png)
}

fn enumerate_screens() -> Result<Vec<MacosScreen>, String> {
    unsafe {
        let _pool = NSAutoreleasePool::new(nil);
        let screens: id = msg_send![class!(NSScreen), screens];
        if screens == nil {
            return Err("NSScreen returned nil.".to_string());
        }

        let count = NSArray::count(screens);
        let mut result = Vec::with_capacity(count as usize);

        for index in 0..count {
            let screen: id = msg_send![screens, objectAtIndex: index];
            if screen == nil {
                continue;
            }

            let frame = NSScreen::frame(screen);
            let description: id = msg_send![screen, deviceDescription];
            let key = NSString::alloc(nil).init_str("NSScreenNumber");
            let screen_number: id = msg_send![description, objectForKey: key];
            let screen_id: u32 = msg_send![screen_number, unsignedIntValue];

            result.push(MacosScreen {
                screen_id,
                x: frame.origin.x as i32,
                y: frame.origin.y as i32,
                width: frame.size.width.max(1.0) as u32,
                height: frame.size.height.max(1.0) as u32,
            });
        }

        Ok(result)
    }
}
