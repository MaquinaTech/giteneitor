//! Quitting from the Dock, and the end of the session, go the same way as the menu: with git working it asks first, and
//! what is not saved yet is saved.

use std::ffi::c_char;
use std::mem::transmute;

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, ffi, sel};
use objc2_app_kit::NSApplication;

use crate::app;

type ShouldTerminate = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize;

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    // NSTerminateNow and NSTerminateCancel.
    usize::from(app::may_end())
}

/// winit's delegate does not answer this question of the system, so the answer is added to it.
pub fn answer_the_system() {
    let Some(thread) = MainThreadMarker::new() else { return };
    let application = NSApplication::sharedApplication(thread);
    let Some(delegate) = application.delegate() else { return };
    let object: &AnyObject = (*delegate).as_ref();
    let class: *const AnyClass = object.class();
    // SAFETY: the class exists while the app does, and the function has the arguments and the result that the types say:
    // an unsigned integer from the object, the selector and another object.
    unsafe {
        let method = transmute::<ShouldTerminate, Imp>(should_terminate);
        let types: *const c_char = c"Q@:@".as_ptr();
        ffi::class_addMethod(class.cast_mut(), sel!(applicationShouldTerminate:), method, types);
    }
    // What a delegate answers is only looked at when it is set.
    application.setDelegate(None);
    application.setDelegate(Some(&delegate));
}
