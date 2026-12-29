//! macOS. A borderless window per screen, at the level of the desktop picture
//! and below the icons.

use super::{Event, Platform, SurfaceInfo, Waker};
use crate::gpu::RawTarget;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSEvent,
    NSEventMask, NSEventModifierFlags, NSEventType, NSScreen, NSWindow, NSWindowCollectionBehavior,
    NSWindowOcclusionState, NSWindowStyleMask,
};
use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
use objc2_foundation::{ns_string, NSDate, NSDefaultRunLoopMode, NSNumber, NSPoint, NSRect};
use raw_window_handle::{
    AppKitDisplayHandle, AppKitWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;
use walltone_protocol::Output;

pub struct MacOs {
    main_thread: MainThreadMarker,
    app: Retained<NSApplication>,
    outputs: Vec<Output>,
    windows: HashMap<String, Retained<NSWindow>>,
    events: Vec<Event>,
}

impl MacOs {
    pub fn connect() -> Result<Self, String> {
        let main_thread = MainThreadMarker::new().ok_or("must run on the main thread")?;
        let app = NSApplication::sharedApplication(main_thread);
        // No Dock icon, no menu bar.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        let outputs = screens(main_thread).into_iter().map(|(output, _)| output).collect();
        Ok(Self { main_thread, app, outputs, windows: HashMap::new(), events: Vec::new() })
    }

    fn refresh_outputs(&mut self) {
        let screens = screens(self.main_thread);
        if screens.iter().map(|(output, _)| output).eq(self.outputs.iter()) {
            return;
        }
        for (output, frame) in &screens {
            if let Some(window) = self.windows.get(&output.id) {
                window.setFrame_display(*frame, true);
                self.events.push(Event::Ready(output.id.clone()));
            }
        }
        self.outputs = screens.into_iter().map(|(output, _)| output).collect();
        self.events.push(Event::OutputsChanged);
    }
}

/// Every screen, and its frame in AppKit's bottom-up coordinates.
fn screens(main_thread: MainThreadMarker) -> Vec<(Output, NSRect)> {
    let screens = NSScreen::screens(main_thread);
    // The first screen holds the origin that other frames are relative to.
    let primary_height = screens.iter().next().map_or(0.0, |s| s.frame().size.height);
    let mut result: Vec<_> = screens
        .iter()
        .filter_map(|screen| {
            let number = screen
                .deviceDescription()
                .objectForKey(ns_string!("NSScreenNumber"))?
                .downcast::<NSNumber>()
                .ok()?;
            let frame = screen.frame();
            let scale = screen.backingScaleFactor();
            let output = Output {
                id: number.unsignedIntValue().to_string(),
                description: screen.localizedName().to_string(),
                x: frame.origin.x as i32,
                y: (primary_height - frame.origin.y - frame.size.height) as i32,
                width: frame.size.width as u32,
                height: frame.size.height as u32,
                scale,
                pixel_width: (frame.size.width * scale) as u32,
                pixel_height: (frame.size.height * scale) as u32,
            };
            Some((output, frame))
        })
        .collect();
    result.sort_by_key(|(output, _)| (output.x, output.y));
    result
}

impl Platform for MacOs {
    fn name(&self) -> &'static str {
        "macos"
    }

    fn outputs(&self) -> Vec<Output> {
        self.outputs.clone()
    }

    fn open(&mut self, id: &str) -> Result<(), String> {
        if self.windows.contains_key(id) {
            return Ok(());
        }
        let (_, frame) = screens(self.main_thread)
            .into_iter()
            .find(|(output, _)| output.id == id)
            .ok_or_else(|| format!("There is no output {id}."))?;
        // SAFETY: not released when closed, so `Retained` stays the only owner.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(self.main_thread),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setLevel(CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as isize);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setIgnoresMouseEvents(true);
        window.setHasShadow(false);
        window.setOpaque(true);
        window.setBackgroundColor(Some(&NSColor::blackColor()));
        window.setFrame_display(frame, true);
        window.orderFrontRegardless();
        self.windows.insert(id.to_string(), window);
        self.events.push(Event::Ready(id.to_string()));
        Ok(())
    }

    fn close(&mut self, id: &str) {
        if let Some(window) = self.windows.remove(id) {
            window.orderOut(None);
            window.close();
        }
    }

    fn surface(&self, id: &str) -> Option<SurfaceInfo> {
        let view = self.windows.get(id)?.contentView()?;
        let output = self.outputs.iter().find(|output| output.id == id)?;
        let view = NonNull::from(&*view).cast();
        Some(SurfaceInfo {
            target: RawTarget {
                display: RawDisplayHandle::AppKit(AppKitDisplayHandle::new()),
                window: RawWindowHandle::AppKit(AppKitWindowHandle::new(view)),
            },
            width: output.pixel_width,
            height: output.pixel_height,
        })
    }

    fn is_covered(&self, id: &str) -> bool {
        self.windows
            .get(id)
            .is_some_and(|w| !w.occlusionState().contains(NSWindowOcclusionState::Visible))
    }

    fn waker(&self) -> Waker {
        Arc::new(|| {
            autoreleasepool(|_| {
                let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                    NSEventType::ApplicationDefined,
                    NSPoint::new(0.0, 0.0),
                    NSEventModifierFlags::empty(),
                    0.0,
                    0,
                    None,
                    0,
                    0,
                    0,
                );
                // SAFETY: AppKit documents posting events as safe from any
                // thread, and the shared application exists by now.
                unsafe {
                    let app: Retained<AnyObject> =
                        objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
                    let _: () = objc2::msg_send![&app, postEvent: event.as_deref(), atStart: false];
                }
            });
        })
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, String> {
        autoreleasepool(|_| {
            let mut until = if self.events.is_empty() {
                timeout.map_or_else(NSDate::distantFuture, |t| {
                    NSDate::dateWithTimeIntervalSinceNow(t.as_secs_f64())
                })
            } else {
                NSDate::distantPast()
            };
            // Sleep for the first event, then take whatever else is there.
            while let Some(event) = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&until),
                unsafe { NSDefaultRunLoopMode },
                true,
            ) {
                self.app.sendEvent(&event);
                until = NSDate::distantPast();
            }
        });
        self.refresh_outputs();
        Ok(std::mem::take(&mut self.events))
    }
}
