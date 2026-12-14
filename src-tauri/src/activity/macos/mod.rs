//! macOS platform implementation for activity capture.
//!
//! Exposes `MacActivityPlatform`, which implements `ActivityPlatform` using native
//! macOS Accessibility APIs, ScreenCaptureKit, Apple Vision OCR, CoreGraphics
//! event taps, and NSPasteboard change tracking.

pub mod ax;
pub mod clipboard;
pub mod disk;
pub(super) mod foreground;
use super::platform::Change;
pub mod input_tap;
pub(crate) mod native;
pub mod ocr;
pub mod permissions;
pub mod screens;

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use objc2::rc::autoreleasepool;

use crate::activity::platform::{
    ActivityPermission, ActivityPlatform, PermissionSnapshot, RawInputEvent, WindowDescriptor,
};
use input_tap::InputTapController;

const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE: i32 = 1;
const K_CG_ANY_INPUT_EVENT_TYPE: u32 = u32::MAX;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state_id: i32, event_type: u32) -> f64;
}

/// The macOS native activity capture platform adapter.
pub struct MacActivityPlatform {
    chromium_settled_pids: HashSet<i32>,
    last_clipboard_change_count: isize,
    input_buffer: Arc<Mutex<VecDeque<RawInputEvent>>>,
    input_controller: Option<InputTapController>,
    input_capture_enabled: bool,
}

impl MacActivityPlatform {
    /// Constructs a new macOS activity platform instance.
    pub fn new() -> Self {
        Self {
            chromium_settled_pids: HashSet::new(),
            last_clipboard_change_count: -1,
            input_buffer: Arc::new(Mutex::new(VecDeque::new())),
            input_controller: None,
            input_capture_enabled: false,
        }
    }
}

impl Default for MacActivityPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivityPlatform for MacActivityPlatform {
    fn permissions(&self) -> PermissionSnapshot {
        permissions::permissions()
    }

    fn request_permission(&self, permission: ActivityPermission) {
        permissions::request_permission(permission);
    }

    fn focused_window(&mut self) -> Option<WindowDescriptor> {
        autoreleasepool(|_| ax::focused_window(&mut self.chromium_settled_pids))
    }

    fn document_reference(
        &mut self,
        window: &WindowDescriptor,
    ) -> Option<(String, Option<String>)> {
        autoreleasepool(|_| ax::document(window))
    }
    fn discard_clipboard(&mut self) {
        self.last_clipboard_change_count =
            autoreleasepool(|_| objc2_app_kit::NSPasteboard::generalPasteboard().changeCount());
    }

    fn describe_focus(&mut self, accessibility: bool) -> Option<WindowDescriptor> {
        if accessibility {
            return self.focused_window();
        }
        autoreleasepool(|_| {
            let app = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication()?;
            Some(WindowDescriptor {
                pid: app.processIdentifier(),
                app_name: app.localizedName()?.to_string(),
                bundle_id: Some(app.bundleIdentifier()?.to_string()),
                ..Default::default()
            })
        })
    }

    fn system_idle_ms(&self) -> Option<u64> {
        // Aggregate duration, not an event tap: no input contents or
        // input-monitoring request are involved.
        let seconds = unsafe {
            CGEventSourceSecondsSinceLastEventType(
                K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE,
                K_CG_ANY_INPUT_EVENT_TYPE,
            )
        };
        let idle = std::time::Duration::try_from_secs_f64(seconds).ok()?;
        u64::try_from(idle.as_millis()).ok()
    }

    fn parallel_windows(&mut self) -> Option<Vec<(WindowDescriptor, bool)>> {
        if !self.permissions().screen_recording.is_granted() {
            return None;
        }
        autoreleasepool(|_| window_states(None))
    }
    fn audio_activity(&mut self) -> super::parallel::AudioActivity {
        process_audio::read()
    }
    fn audio_windows(&mut self, pids: &[i32]) -> Vec<WindowDescriptor> {
        autoreleasepool(|_| {
            if !self.permissions().screen_recording.is_granted() {
                return pids.iter().filter_map(|pid| {
                    let app=objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(*pid)?;
                    Some(WindowDescriptor{pid:*pid,app_name:app.localizedName()?.to_string(),bundle_id:Some(app.bundleIdentifier()?.to_string()),..Default::default()})
                }).collect();
            }
            window_states(Some(pids))
                .unwrap_or_default()
                .into_iter()
                .map(|(w, _)| w)
                .collect()
        })
    }

    fn secondary_windows(&mut self) -> Vec<WindowDescriptor> {
        autoreleasepool(|_| screens::secondary_windows(&mut self.chromium_settled_pids))
    }

    fn accessibility_text(&mut self, window: &WindowDescriptor) -> Option<String> {
        autoreleasepool(|_| ax::accessibility_text(window))
    }

    fn ocr_text(&mut self, window: &WindowDescriptor) -> Option<String> {
        autoreleasepool(|_| ocr::ocr_text(window))
    }

    fn clipboard_text_if_changed(&mut self) -> Option<String> {
        autoreleasepool(|_| {
            clipboard::clipboard_text_if_changed(&mut self.last_clipboard_change_count)
        })
    }

    fn set_input_capture(&mut self, enabled: bool) {
        self.input_capture_enabled = enabled;
        if enabled {
            if self.input_controller.is_none() {
                let perms = self.permissions();
                if perms.input_monitoring.is_granted() {
                    self.input_controller =
                        InputTapController::start(Arc::clone(&self.input_buffer));
                }
            } else if let Some(ctrl) = &self.input_controller {
                ctrl.set_enabled(true);
            }
        } else if let Some(ctrl) = &self.input_controller {
            ctrl.set_enabled(false);
        }
    }

    fn drain_input_events(&mut self) -> Vec<RawInputEvent> {
        if let Some(ctrl) = &self.input_controller {
            ctrl.drain()
        } else {
            let mut q = match self.input_buffer.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            q.drain(..).collect()
        }
    }

    fn free_disk_bytes(&self, path: &Path) -> Option<u64> {
        disk::free_disk_bytes(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mac_activity_platform_instantiation() {
        let mut platform = MacActivityPlatform::new();
        let _ = platform.permissions();
        assert_eq!(platform.drain_input_events().len(), 0);
        assert!(platform.free_disk_bytes(Path::new("/")).is_some());
    }
}

fn window_states(pids: Option<&[i32]>) -> Option<Vec<(WindowDescriptor, bool)>> {
    let windows = native::window_list(false)?;
    Some(
        windows
            .into_iter()
            .filter(|w| {
                w.layer == 0
                    && w.bounds.width > 0.0
                    && w.bounds.height > 0.0
                    && pids.map_or(true, |ids| ids.contains(&w.pid))
            })
            .filter_map(|w| {
                let app =
                    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(
                        w.pid,
                    )?;
                Some((
                    WindowDescriptor {
                        pid: w.pid,
                        app_name: app.localizedName()?.to_string(),
                        bundle_id: Some(app.bundleIdentifier()?.to_string()),
                        window_title: Some(w.title),
                        window_id: Some(w.window_id),
                        ..Default::default()
                    },
                    w.is_on_screen,
                ))
            })
            .collect(),
    )
}

/// Core Audio HAL process properties only. No AudioUnit, tap, callback or IO.
mod process_audio {
    use crate::activity::parallel::AudioActivity;
    use std::ptr::null;
    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }
    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyDataSize(
            id: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const std::ffi::c_void,
            size: *mut u32,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            id: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const std::ffi::c_void,
            size: *mut u32,
            data: *mut std::ffi::c_void,
        ) -> i32;
    }
    fn address(key: &[u8; 4]) -> Address {
        Address {
            selector: u32::from_be_bytes(*key),
            scope: u32::from_be_bytes(*b"glob"),
            element: 0,
        }
    }
    fn property(id: u32, key: &[u8; 4]) -> Option<u32> {
        let mut size = 4;
        let mut value = 0u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                id,
                &address(key),
                0,
                null(),
                &mut size,
                (&mut value as *mut u32).cast(),
            )
        };
        (status == 0 && size == 4).then_some(value)
    }
    fn processes() -> Option<Vec<u32>> {
        let key = address(b"prs#");
        let mut size = 0;
        if unsafe { AudioObjectGetPropertyDataSize(1, &key, 0, null(), &mut size) } != 0
            || size > 65536
            || size % 4 != 0
        {
            return None;
        }
        let mut objects = vec![0u32; size as usize / 4];
        if size > 0
            && unsafe {
                AudioObjectGetPropertyData(
                    1,
                    &key,
                    0,
                    null(),
                    &mut size,
                    objects.as_mut_ptr().cast(),
                )
            } != 0
        {
            return None;
        }
        objects.truncate(size as usize / 4);
        Some(objects)
    }
    pub(super) fn read() -> AudioActivity {
        let Some(objects) = processes() else {
            return AudioActivity::default();
        };
        let active = |device: &[u8; 4], selector: &[u8; 4]| {
            if property(1, device)? == 0 {
                return None;
            }
            let mut pids = Vec::new();
            for &id in &objects {
                if property(id, selector)? != 0 {
                    let pid = i32::try_from(property(id, b"ppid")?).ok()?;
                    if pid <= 0 {
                        return None;
                    }
                    pids.push(pid);
                }
            }
            Some(pids)
        };
        AudioActivity {
            output: active(b"dOut", b"piro"),
            microphone: active(b"dIn ", b"piri"),
        }
    }
}
