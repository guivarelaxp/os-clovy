//! AppKit owns the observer blocks. They enqueue identity and time only.
//! Registration tokens live for the capture loop, including while input is off.
use super::Change;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::Message;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol, NSString};
use std::ptr::NonNull;
use std::sync::Arc;

pub(in crate::activity) struct Observer {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: token came from this center and is retained until removal.
        unsafe {
            self.center.removeObserver(self.token.as_ref());
        }
    }
}

fn observe_on(
    center: &NSNotificationCenter,
    name: &NSString,
    callback: impl Fn(&NSNotification) + Send + Sync + 'static,
) -> Observer {
    let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
        // SAFETY: Foundation lends a valid notification for the call.
        callback(unsafe { notification.as_ref() });
    });
    // SAFETY: the center copies the block and may call it on any thread.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
    };
    Observer {
        center: center.retain(),
        token,
    }
}

pub(in crate::activity) fn install(send: Arc<dyn Fn(Change) + Send + Sync>) -> Vec<Observer> {
    let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace().notificationCenter();
    let distributed = objc2_foundation::NSDistributedNotificationCenter::defaultCenter();
    install_on(&workspace, &distributed, send, |app| {
        app.processIdentifier()
    })
}

fn install_on(
    workspace: &NSNotificationCenter,
    distributed: &NSNotificationCenter,
    send: Arc<dyn Fn(Change) + Send + Sync>,
    pid_of: impl Fn(&objc2_app_kit::NSRunningApplication) -> i32 + Send + Sync + 'static,
) -> Vec<Observer> {
    use objc2_app_kit::{
        NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification,
        NSWorkspaceDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
        NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::ns_string;
    let activate = Arc::clone(&send);
    // SAFETY: the framework constants are available throughout the app lifetime.
    let mut tokens = vec![observe_on(
        workspace,
        unsafe { NSWorkspaceDidActivateApplicationNotification },
        move |note| {
            let pid = note
                .userInfo()
                .and_then(|info| info.objectForKey(unsafe { NSWorkspaceApplicationKey }))
                .and_then(|object| {
                    object
                        .downcast_ref::<objc2_app_kit::NSRunningApplication>()
                        .map(&pid_of)
                        .filter(|pid| *pid > 0)
                });
            activate(match pid {
                Some(pid) => Change::Focus(pid, None),
                None => Change::Unknown,
            });
        },
    )];
    for (name, event) in unsafe {
        [
            (NSWorkspaceWillSleepNotification, Change::Sleep(true)),
            (NSWorkspaceDidWakeNotification, Change::Sleep(false)),
            (
                NSWorkspaceSessionDidResignActiveNotification,
                Change::Session(true),
            ),
            (
                NSWorkspaceSessionDidBecomeActiveNotification,
                Change::Session(false),
            ),
        ]
    } {
        let notify = Arc::clone(&send);
        tokens.push(observe_on(workspace, name, move |_| notify(event)));
    }
    for (name, locked) in [
        (ns_string!("com.apple.screenIsLocked"), true),
        (ns_string!("com.apple.screenIsUnlocked"), false),
    ] {
        let notify = Arc::clone(&send);
        tokens.push(observe_on(distributed, name, move |_| {
            notify(Change::Lock(locked))
        }));
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::{
        NSRunningApplication, NSWorkspaceApplicationKey,
        NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidWakeNotification,
        NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{ns_string, NSDictionary};
    use std::sync::Mutex;

    #[test]
    fn precision_boundary_native_notification_delivers_both_switches_and_lock_without_live_data() {
        objc2::rc::autoreleasepool(|_| {
            let workspace = NSNotificationCenter::new();
            let distributed = NSNotificationCenter::new();
            let changes = Arc::new(Mutex::new(Vec::new()));
            let sink = changes.clone();
            // An unbundled test executable can report -1. Deliver a controlled
            // A -> B -> A through the native userInfo and notification APIs.
            let source = std::sync::atomic::AtomicI32::new(200);
            let tokens = install_on(
                &workspace,
                &distributed,
                Arc::new(move |change| sink.lock().unwrap().push(change)),
                move |_| source.swap(100, std::sync::atomic::Ordering::SeqCst),
            );
            let process = NSRunningApplication::currentApplication();
            let activation = unsafe { NSWorkspaceDidActivateApplicationNotification };
            // SAFETY: erase only the generic types of the immutable dictionary.
            // The two local notification centers belong exclusively to the test.
            unsafe {
                let info = NSDictionary::<NSString, NSRunningApplication>::from_slices(
                    &[NSWorkspaceApplicationKey],
                    &[&process],
                );
                let info = Retained::cast_unchecked::<NSDictionary>(info);
                for _ in 0..2 {
                    workspace.postNotificationName_object_userInfo(activation, None, Some(&info));
                }
                distributed
                    .postNotificationName_object(ns_string!("com.apple.screenIsLocked"), None);
                workspace.postNotificationName_object(NSWorkspaceWillSleepNotification, None);
                workspace.postNotificationName_object(NSWorkspaceDidWakeNotification, None);
                distributed
                    .postNotificationName_object(ns_string!("com.apple.screenIsUnlocked"), None);
                workspace.postNotificationName_object(activation, None);
                drop(tokens);
                workspace.postNotificationName_object(activation, None);
            }
            assert_eq!(
                *changes.lock().unwrap(),
                [
                    Change::Focus(200, None),
                    Change::Focus(100, None),
                    Change::Lock(true),
                    Change::Sleep(true),
                    Change::Sleep(false),
                    Change::Lock(false),
                    Change::Unknown
                ]
            );
        });
    }
}
