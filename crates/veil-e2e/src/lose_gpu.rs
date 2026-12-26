//! A Vulkan layer that loses the graphics card. Once the file named by `VEIL_LOSE_GPU` is written,
//! every device made before that answers that it is lost, as they do when their driver starts
//! again or the computer has slept; those made later work. While there is a file named as
//! `VEIL_NO_GPU` says, no device can be made at all.
//!
//! It is a library of its own because the Vulkan loader is what loads it, into the `veil` under
//! test. `scenarios/failures.rs` writes the description the loader finds it by.

#![cfg(target_os = "linux")]
// The interface of the Vulkan loader is made of pointers.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::mem::transmute;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

/// An instance, a physical device, a device or a queue. The first word of what it points to is the
/// same for all that belong together, and tells them from the rest.
type Handle = *mut c_void;
type Function = Option<unsafe extern "system" fn()>;
type Lookup = unsafe extern "system" fn(Handle, *const c_char) -> Function;

const SUCCESS: i32 = 0;
const INITIALIZATION_FAILED: i32 = -3;
const DEVICE_LOST: i32 = -4;

/// `VkInstanceCreateInfo` and `VkDeviceCreateInfo` as far as they matter here, and whatever hangs
/// from them.
#[repr(C)]
struct Info {
    kind: i32,
    next: *mut Info,
}

/// `VkLayerInstanceCreateInfo` and `VkLayerDeviceCreateInfo`.
#[repr(C)]
struct LayerInfo {
    info: Info,
    function: i32,
    link: *mut Link,
}

/// `VkLayerInstanceLink` and `VkLayerDeviceLink`: how to reach the next layer, or the driver.
#[repr(C)]
struct Link {
    next: *mut Link,
    of_instance: Lookup,
    of_device: Lookup,
}

/// `VkNegotiateLayerInterface`.
#[repr(C)]
pub struct Interface {
    kind: i32,
    next: *mut c_void,
    version: u32,
    of_instance: Option<Lookup>,
    of_device: Option<Lookup>,
    of_physical_device: Option<Lookup>,
}

/// What comes after this layer for an instance or a device.
#[derive(Clone, Copy)]
struct Below {
    handle: usize,
    lookup: Lookup,
    made: SystemTime,
}

static KNOWN: LazyLock<Mutex<HashMap<usize, Below>>> = LazyLock::new(Mutex::default);

fn known() -> MutexGuard<'static, HashMap<usize, Below>> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// # Safety
/// `handle` comes from Vulkan.
unsafe fn family(handle: Handle) -> usize {
    unsafe { *handle.cast::<usize>() }
}

unsafe fn below(handle: Handle) -> Below {
    known()[&unsafe { family(handle) }]
}

/// The function called `name` that the next layer, or the driver, has for `handle`.
unsafe fn next(handle: Handle, name: &CStr) -> Function {
    let below = unsafe { below(handle) };
    unsafe { (below.lookup)(below.handle as Handle, name.as_ptr()) }
}

/// When the file was written that the variable called `name` names, if there is one.
fn written(name: &str) -> Option<SystemTime> {
    let file = std::env::var_os(name)?;
    std::fs::metadata(file).ok()?.modified().ok()
}

unsafe fn is_lost(handle: Handle) -> bool {
    written("VEIL_LOSE_GPU").is_some_and(|written| written > unsafe { below(handle) }.made)
}

/// The step of the loader's chain that is for this layer, moved on to the one after it.
unsafe fn take_link(info: *mut Info, kind: i32) -> Option<Link> {
    let mut at = info;
    while !at.is_null() {
        let layer = at.cast::<LayerInfo>();
        if unsafe { (*at).kind == kind && (*layer).function == 0 } {
            let link = unsafe { (*layer).link.read() };
            unsafe { (*layer).link = link.next };
            return Some(link);
        }
        at = unsafe { (*at).next };
    }
    None
}

unsafe extern "system" fn create_instance(
    info: *mut Info,
    allocator: *const c_void,
    made: *mut Handle,
) -> i32 {
    type Create = unsafe extern "system" fn(*mut Info, *const c_void, *mut Handle) -> i32;
    let Some(link) = (unsafe { take_link(info, 47) }) else {
        return INITIALIZATION_FAILED;
    };
    let lookup = link.of_instance;
    let create = unsafe { lookup(std::ptr::null_mut(), c"vkCreateInstance".as_ptr()) };
    let result = unsafe { transmute::<Function, Create>(create)(info, allocator, made) };
    if result == SUCCESS {
        unsafe { remember(*made, lookup) };
    }
    result
}

unsafe extern "system" fn create_device(
    card: Handle,
    info: *mut Info,
    allocator: *const c_void,
    made: *mut Handle,
) -> i32 {
    type Create = unsafe extern "system" fn(Handle, *mut Info, *const c_void, *mut Handle) -> i32;
    let Some(link) = (unsafe { take_link(info, 48) }) else {
        return INITIALIZATION_FAILED;
    };
    if written("VEIL_NO_GPU").is_some() {
        // A driver that is starting again does not say so at once.
        thread::sleep(Duration::from_millis(200));
        return INITIALIZATION_FAILED;
    }
    let instance = unsafe { below(card) }.handle as Handle;
    let create = unsafe { (link.of_instance)(instance, c"vkCreateDevice".as_ptr()) };
    let result = unsafe { transmute::<Function, Create>(create)(card, info, allocator, made) };
    if result == SUCCESS {
        unsafe { remember(*made, link.of_device) };
    }
    result
}

unsafe fn remember(handle: Handle, lookup: Lookup) {
    let below = Below {
        handle: handle as usize,
        lookup,
        made: SystemTime::now(),
    };
    known().insert(unsafe { family(handle) }, below);
}

/// `vkDestroyInstance` and `vkDestroyDevice`.
unsafe fn destroy(handle: Handle, allocator: *const c_void, name: &CStr) {
    type Destroy = unsafe extern "system" fn(Handle, *const c_void);
    if handle.is_null() {
        return;
    }
    let destroy = unsafe { next(handle, name) };
    known().remove(&unsafe { family(handle) });
    unsafe { transmute::<Function, Destroy>(destroy)(handle, allocator) };
}

unsafe extern "system" fn destroy_instance(instance: Handle, allocator: *const c_void) {
    unsafe { destroy(instance, allocator, c"vkDestroyInstance") };
}

unsafe extern "system" fn destroy_device(device: Handle, allocator: *const c_void) {
    unsafe { destroy(device, allocator, c"vkDestroyDevice") };
}

/// The functions that tell when a device is lost. Each does what the next one of its name does
/// until it is.
macro_rules! losing {
    ($($name:ident = $vulkan:literal ($($value:ident: $kind:ty),*);)*) => {
        $(unsafe extern "system" fn $name(on: Handle, $($value: $kind),*) -> i32 {
            type Next = unsafe extern "system" fn(Handle, $($kind),*) -> i32;
            if unsafe { is_lost(on) } {
                return DEVICE_LOST;
            }
            unsafe { transmute::<Function, Next>(next(on, $vulkan))(on, $($value),*) }
        })*

        fn of_device(name: &CStr) -> Function {
            $(if name == $vulkan {
                return Some(unsafe { transmute::<*const (), unsafe extern "system" fn()>($name as *const ()) });
            })*
            None
        }
    };
}

losing! {
    queue_submit = c"vkQueueSubmit" (count: u32, work: *const c_void, fence: u64);
    queue_submit2 = c"vkQueueSubmit2" (count: u32, work: *const c_void, fence: u64);
    queue_submit2_khr = c"vkQueueSubmit2KHR" (count: u32, work: *const c_void, fence: u64);
    queue_wait_idle = c"vkQueueWaitIdle" ();
    queue_present = c"vkQueuePresentKHR" (what: *const c_void);
    device_wait_idle = c"vkDeviceWaitIdle" ();
    wait_for_fences = c"vkWaitForFences" (count: u32, fences: *const u64, all: u32, limit: u64);
    fence_status = c"vkGetFenceStatus" (fence: u64);
    wait_semaphores = c"vkWaitSemaphores" (which: *const c_void, limit: u64);
    wait_semaphores_khr = c"vkWaitSemaphoresKHR" (which: *const c_void, limit: u64);
    semaphore_value = c"vkGetSemaphoreCounterValue" (semaphore: u64, value: *mut u64);
    semaphore_value_khr = c"vkGetSemaphoreCounterValueKHR" (semaphore: u64, value: *mut u64);
    next_image = c"vkAcquireNextImageKHR"
        (chain: u64, limit: u64, semaphore: u64, fence: u64, image: *mut u32);
    next_image2 = c"vkAcquireNextImage2KHR" (what: *const c_void, image: *mut u32);
}

/// The function of this layer called `name`, if it has one.
fn own(name: &CStr) -> Function {
    let own = match name.to_bytes() {
        b"vkGetInstanceProcAddr" => function_of_instance as *const (),
        b"vkGetDeviceProcAddr" => function_of_device as *const (),
        b"vkCreateInstance" => create_instance as *const (),
        b"vkDestroyInstance" => destroy_instance as *const (),
        b"vkCreateDevice" => create_device as *const (),
        b"vkDestroyDevice" => destroy_device as *const (),
        _ => return of_device(name),
    };
    // SAFETY: all of these are functions, and whoever asks for one by name knows its arguments.
    Some(unsafe { transmute::<*const (), unsafe extern "system" fn()>(own) })
}

unsafe extern "system" fn function_of_instance(instance: Handle, name: *const c_char) -> Function {
    let name = unsafe { CStr::from_ptr(name) };
    if instance.is_null() {
        return own(name);
    }
    // One that the driver does not have is not there, whatever this layer can do.
    unsafe { next(instance, name) }.and_then(|theirs| own(name).or(Some(theirs)))
}

unsafe extern "system" fn function_of_device(device: Handle, name: *const c_char) -> Function {
    let name = unsafe { CStr::from_ptr(name) };
    unsafe { next(device, name) }.and_then(|theirs| own(name).or(Some(theirs)))
}

/// The first thing the loader calls.
///
/// # Safety
/// `interface` is the loader's.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vkNegotiateLoaderLayerInterfaceVersion(
    interface: *mut Interface,
) -> i32 {
    let interface = unsafe { &mut *interface };
    interface.version = 2;
    interface.of_instance = Some(function_of_instance);
    interface.of_device = Some(function_of_device);
    interface.of_physical_device = None;
    SUCCESS
}
