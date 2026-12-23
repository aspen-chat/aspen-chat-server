//! Aspen fork: the system's Text size (System Settings > Accessibility > Display > Text size),
//! which `MacPlatform` reports as `Platform::text_scale_factor` and follows while the app runs.
//!
//! macOS documents no way for an AppKit app to read it. The setting writes the `FontSizeCategory`
//! key of the `com.apple.universalaccess` domain: a dictionary whose `global` names the notch, beside
//! entries for some of Apple's own apps, which the setting can size apart. The app reads `global`.
//! [`NOTCHES`] holds the body text size Apple's own apps (Calendar, Messages, Voice Control's labels)
//! give each notch, as measured on macOS 27, and the factor is that size over the default's.
//!
//! The value is read through an `NSUserDefaults` suite of the domain, whose search list begins with
//! the argument domain, so a launch argument `-FontSizeCategory '{global = AX2;}'` stands in for
//! the setting. Key-value observation of the suite hears a write another process makes, as System
//! Settings' is: the preferences daemon tells every process reading the domain. Moving the slider
//! writes the domain more than once a notch, so the value is read again [`SETTLE`] after the first
//! word of a change, and the change is reported only when the factor differs from the one held.

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{
    MainThreadMarker, class, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel},
    sel,
};
use objc2_foundation::NSString;
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_void},
    ptr,
    rc::{Rc, Weak},
    sync::OnceLock,
    time::Duration,
};

/// The domain the Text size setting writes.
pub const UNIVERSAL_ACCESS: &str = "com.apple.universalaccess";

/// The key of the domain that holds the setting.
const KEY: &str = "FontSizeCategory";

/// The entry of [`KEY`]'s dictionary that names the notch every app without one of its own follows.
const GLOBAL: &str = "global";

/// The body text size, in points, of Apple's own apps at the default notch, which is a factor of 1.
const DEFAULT_POINTS: f32 = 13.;

/// Each notch of the slider, left to right, as `global` names it, and the body text size in points
/// Apple's own apps give it. `DEFAULT` is the notch a Mac starts at; `M`, one to its right, draws
/// at the same size.
pub(crate) const NOTCHES: [(&str, f32); 15] = [
    ("XXXS", 9.),
    ("XXS", 10.),
    ("XS", 11.),
    ("S", 12.),
    ("DEFAULT", DEFAULT_POINTS),
    ("M", 13.),
    ("L", 14.),
    ("XL", 15.),
    ("XXL", 16.),
    ("XXXL", 17.),
    ("AX1", 20.),
    ("AX2", 24.),
    ("AX3", 29.),
    ("AX4", 35.),
    ("AX5", 42.),
];

/// How long after the first word of a change the value is read again, so the writes of one notch,
/// or of a quick drag across several, are drawn once.
pub const SETTLE: Duration = Duration::from_millis(100);

/// The factor of the notch `global` names: its size over the default's. The default notch, an
/// absent value, and a name no notch has (a later macOS's) are 1.
pub fn factor_of(global: Option<&str>) -> f32 {
    global
        .and_then(|global| NOTCHES.iter().find(|(name, _)| *name == global))
        .map_or(1., |(_, points)| points / DEFAULT_POINTS)
}

/// Text size, read from a domain and followed until dropped. Made and used on the main thread.
pub struct TextSize {
    shared: Rc<Shared>,
    observer: Retained<AnyObject>,
}

struct Shared {
    /// The suite of the domain read.
    defaults: Retained<AnyObject>,
    factor: Cell<f32>,
    /// Whether a read is due, [`SETTLE`] after the change that asked for it.
    settling: Cell<bool>,
    on_change: RefCell<Option<Box<dyn FnMut()>>>,
}

/// The observer's instance variable: a `Box<Weak<Shared>>`, null once its [`TextSize`] is dropped.
/// Read and written on the main thread alone.
const SHARED_IVAR: &CStr = c"shared";

impl TextSize {
    /// Reads Text size from `domain`'s `FontSizeCategory` and follows it: [`UNIVERSAL_ACCESS`],
    /// where System Settings writes it, or a domain of a test's own. `None` where `domain` cannot be
    /// a suite: the app's own domain, or the global domain.
    pub fn follow(domain: &str, _: MainThreadMarker) -> Option<Self> {
        // SAFETY: `initWithSuiteName:` answers an initialized `NSUserDefaults` or nil; the observer
        // is an instance of the class `observer_class` declares, with the ivar it reads, and is
        // removed from the suite in `drop` before the state it points at goes.
        unsafe {
            let allocated: Allocated<AnyObject> = msg_send![class!(NSUserDefaults), alloc];
            let defaults: Option<Retained<AnyObject>> =
                msg_send![allocated, initWithSuiteName: &*NSString::from_str(domain)];
            let defaults = defaults?;
            let shared = Rc::new(Shared {
                factor: Cell::new(read(&defaults)),
                defaults,
                settling: Cell::new(false),
                on_change: RefCell::new(None),
            });
            let observer: Retained<AnyObject> = msg_send![observer_class(), new];
            let weak = Box::into_raw(Box::new(Rc::downgrade(&shared))).cast::<c_void>();
            *shared_ivar(&observer).load_ptr::<*mut c_void>(&observer) = weak;
            let _: () = msg_send![
                &*shared.defaults,
                addObserver: &*observer,
                forKeyPath: &*NSString::from_str(KEY),
                options: 0usize,
                context: ptr::null_mut::<c_void>()
            ];
            Some(TextSize { shared, observer })
        }
    }

    /// The factor the setting gives text, as last read.
    pub fn factor(&self) -> f32 {
        self.shared.factor.get()
    }

    /// Calls `callback` each time the factor changes, in place of any callback given before.
    pub fn on_change(&self, callback: Box<dyn FnMut()>) {
        self.shared.on_change.replace(Some(callback));
    }
}

impl Drop for TextSize {
    fn drop(&mut self) {
        // SAFETY: the observer was added for this key path in `follow`; its ivar holds the box
        // `follow` made, which a read already dispatched finds null after this.
        unsafe {
            let _: () = msg_send![
                &*self.shared.defaults,
                removeObserver: &*self.observer,
                forKeyPath: &*NSString::from_str(KEY)
            ];
            let slot = shared_ivar(&self.observer).load_ptr::<*mut c_void>(&self.observer);
            drop(Box::from_raw((*slot).cast::<Weak<Shared>>()));
            *slot = ptr::null_mut();
        }
    }
}

impl Shared {
    /// A change was heard: reads the value [`SETTLE`] from now, unless a read is already due.
    fn heard(&self, observer: &AnyObject) {
        if self.settling.replace(true) {
            return;
        }
        let when = DispatchTime::try_from(SETTLE).unwrap_or(DispatchTime::NOW);
        // SAFETY: the context is a retained observer, released on the main queue in `settle`.
        unsafe {
            DispatchQueue::exec_after_f(when, DispatchQueue::main(), retained(observer), settle);
        }
    }

    fn settle(&self) {
        self.settling.set(false);
        let factor = read(&self.defaults);
        if factor == self.factor.replace(factor) {
            return;
        }
        let callback = self.on_change.take();
        if let Some(mut callback) = callback {
            callback();
            self.on_change.borrow_mut().get_or_insert(callback);
        }
    }
}

/// The factor `defaults` holds now.
fn read(defaults: &AnyObject) -> f32 {
    // SAFETY: `objectForKey:` answers an object or nil; each is checked to be the class it is used
    // as before it is used so.
    unsafe {
        let value: Option<Retained<AnyObject>> =
            msg_send![defaults, objectForKey: &*NSString::from_str(KEY)];
        let global = value
            .filter(|value| is_kind(value, class!(NSDictionary)))
            .and_then(|categories| -> Option<Retained<AnyObject>> {
                msg_send![&*categories, objectForKey: &*NSString::from_str(GLOBAL)]
            })
            .filter(|global| is_kind(global, class!(NSString)));
        let global = global.map(|global| Retained::cast_unchecked::<NSString>(global).to_string());
        factor_of(global.as_deref())
    }
}

fn is_kind(object: &AnyObject, class: &AnyClass) -> bool {
    // SAFETY: every object answers `isKindOfClass:`.
    let kind: Bool = unsafe { msg_send![object, isKindOfClass: class] };
    kind.as_bool()
}

/// `observer` retained, as a dispatched function's context.
fn retained(observer: &AnyObject) -> *mut c_void {
    // SAFETY: `observer` is a live object; the pointer is released once by `Retained::from_raw`.
    unsafe {
        Retained::into_raw(Retained::retain(ptr::from_ref(observer).cast_mut()).expect("not null"))
            .cast()
    }
}

/// The observer class: an `NSObject` that tells the main thread of every change it is told of.
fn observer_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut decl = ClassBuilder::new(c"GPUITextSizeObserver", class!(NSObject))
            .expect("failed to register GPUITextSizeObserver");
        decl.add_ivar::<*mut c_void>(SHARED_IVAR);
        // SAFETY: the method has the signature of `observeValueForKeyPath:ofObject:change:context:`.
        unsafe {
            decl.add_method(
                sel!(observeValueForKeyPath:ofObject:change:context:),
                observe
                    as extern "C-unwind" fn(
                        _,
                        Sel,
                        *mut AnyObject,
                        *mut AnyObject,
                        *mut AnyObject,
                        *mut c_void,
                    ),
            );
        }
        decl.register()
    })
}

fn shared_ivar(observer: &AnyObject) -> &objc2::runtime::Ivar {
    observer
        .class()
        .instance_variable(SHARED_IVAR)
        .expect("shared ivar is missing")
}

/// Key-value observation's word of a change, on whichever thread made it known: passed to the main
/// queue, where the state lives, without touching it here.
extern "C-unwind" fn observe(
    this: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
    _: *mut AnyObject,
    _: *mut AnyObject,
    _: *mut c_void,
) {
    // SAFETY: the context is a retained observer, released on the main queue in `heard`.
    unsafe { DispatchQueue::main().exec_async_f(retained(this), heard) };

    extern "C" fn heard(context: *mut c_void) {
        // SAFETY: `retained` made the context; this releases it.
        let observer =
            unsafe { Retained::from_raw(context.cast::<AnyObject>()) }.expect("not null");
        if let Some(shared) = shared_of(&observer) {
            shared.heard(&observer);
        }
    }
}

extern "C" fn settle(context: *mut c_void) {
    // SAFETY: `retained` made the context; this releases it.
    let observer = unsafe { Retained::from_raw(context.cast::<AnyObject>()) }.expect("not null");
    if let Some(shared) = shared_of(&observer) {
        shared.settle();
    }
}

/// The state `observer` tells of, while its [`TextSize`] lives. Called on the main queue alone.
fn shared_of(observer: &AnyObject) -> Option<Rc<Shared>> {
    // SAFETY: the ivar holds the box `TextSize::follow` made, or null once it is dropped; both are
    // read and written on the main thread alone.
    unsafe {
        let weak = *shared_ivar(observer).load::<*mut c_void>(observer);
        weak.cast::<Weak<Shared>>().as_ref()?.upgrade()
    }
}

#[cfg(test)]
mod tests {
    use super::{NOTCHES, factor_of};

    /// Every notch's factor is the body size Apple's own apps give it over 13 pt, measured on
    /// macOS 27 notch by notch; the default notch, an absent value, and an unknown name are 1.
    #[test]
    fn each_notch_sizes_text_as_apples_apps_do() {
        let measured = [
            ("XXXS", 9.),
            ("XXS", 10.),
            ("XS", 11.),
            ("S", 12.),
            ("DEFAULT", 13.),
            ("M", 13.),
            ("L", 14.),
            ("XL", 15.),
            ("XXL", 16.),
            ("XXXL", 17.),
            ("AX1", 20.),
            ("AX2", 24.),
            ("AX3", 29.),
            ("AX4", 35.),
            ("AX5", 42.),
        ];
        assert_eq!(NOTCHES.len(), measured.len(), "the slider has 15 notches");
        for (name, points) in measured {
            assert_eq!(factor_of(Some(name)), points / 13., "{name}");
        }
        assert_eq!(factor_of(None), 1.);
        for unknown in [
            "",
            "default",
            "UseGlobal",
            "AX6",
            "UICTContentSizeCategoryL",
        ] {
            assert_eq!(factor_of(Some(unknown)), 1., "{unknown:?}");
        }
    }
}
