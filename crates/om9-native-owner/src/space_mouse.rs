// SPDX-License-Identifier: LGPL-2.1-or-later
//! Raw HID reports of a 3Dconnexion 3D mouse on Windows.
//!
//! winit forwards only mouse and keyboard raw input, so the multi-axis controller class is
//! registered by a private thread that owns a message-only window. The thread sleeps in
//! `GetMessageW`: it costs nothing while the device rests. Decoding is the caller's job.
use std::{io, sync::mpsc, thread::JoinHandle};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
    UI::{
        Input::{
            GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
            RAWINPUTHEADER, RID_DEVICE_INFO, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
            RIDI_DEVICEINFO, RIM_TYPEHID, RegisterRawInputDevices,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, GetMessageW,
            GetWindowThreadProcessId, HWND_MESSAGE, MSG, PostThreadMessageW, WM_INPUT, WM_QUIT,
        },
    },
};

const GENERIC_DESKTOP: u16 = 0x01;
const MULTI_AXIS_CONTROLLER: u16 = 0x08;
const VENDORS: [u32; 2] = [0x046d, 0x256f];
/// Known reports are at most a few dozen bytes; larger packets are not ours.
const PACKET_WORDS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packet<'a> {
    /// One HID report, starting with its report id.
    Report { product: u32, data: &'a [u8] },
    /// The device moved while another application was in front.
    Background,
}

/// Owns the reader thread; dropping it unregisters the device class and joins the thread.
pub struct Reader {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    pub fn start(sink: impl FnMut(Packet<'_>) + Send + 'static) -> io::Result<Self> {
        let (ready, started) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("om9-space-mouse".into())
            .spawn(move || run(sink, &ready))?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok(Self { thread_id, thread: Some(thread) }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => Err(io::Error::other("3D mouse reader stopped during start")),
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: posting a scalar message; the thread created its queue before reporting ready.
        let posted = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } != 0;
        if let Some(thread) = self.thread.take()
            && (posted || thread.is_finished())
        {
            let _ = thread.join();
        }
    }
}

fn register(flags: u32, target: HWND) -> io::Result<()> {
    let device = RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: MULTI_AXIS_CONTROLLER,
        dwFlags: flags,
        hwndTarget: target,
    };
    // SAFETY: one initialized descriptor with its exact size; the call copies it.
    if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn run(mut sink: impl FnMut(Packet<'_>), ready: &mpsc::SyncSender<io::Result<u32>>) {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    // SAFETY: a message-only window of a system class; it is used and destroyed on this thread.
    let window = unsafe {
        CreateWindowExW(
            0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE,
            std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(),
        )
    };
    if window.is_null() {
        let _ = ready.send(Err(io::Error::last_os_error()));
        return;
    }
    // INPUTSINK is needed because this window never has the focus; `in_front` filters instead.
    if let Err(error) = register(RIDEV_INPUTSINK, window) {
        // SAFETY: the window was created above on this thread.
        unsafe { DestroyWindow(window) };
        let _ = ready.send(Err(error));
        return;
    }
    // SAFETY: scalar query without preconditions.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    let mut packet = [0u64; PACKET_WORDS];
    // The last device is remembered, so its identity is queried once, not once per report.
    let mut known: Option<(isize, Option<u32>)> = None;
    loop {
        let mut message = MSG::default();
        // SAFETY: `message` is a valid out pointer; a null window receives the thread's messages.
        if unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } <= 0 {
            break;
        }
        if message.message == WM_INPUT {
            if in_front() {
                read(message.lParam, &mut packet, &mut known, &mut sink);
            } else {
                sink(Packet::Background);
            }
        }
        // SAFETY: forwards the message just received; WM_INPUT needs this for its cleanup.
        unsafe { DefWindowProcW(message.hwnd, message.message, message.wParam as WPARAM, message.lParam as LPARAM) };
    }
    let _ = register(RIDEV_REMOVE, std::ptr::null_mut());
    // SAFETY: the window was created above on this thread.
    unsafe { DestroyWindow(window) };
}

fn in_front() -> bool {
    let mut process = 0;
    // SAFETY: a stale or null window handle only makes the query return zero.
    unsafe {
        let window = GetForegroundWindow();
        !window.is_null()
            && GetWindowThreadProcessId(window, &mut process) != 0
            && process == GetCurrentProcessId()
    }
}

/// The product id when the device is made by 3Dconnexion.
fn product(device: windows_sys::Win32::Foundation::HANDLE) -> Option<u32> {
    let mut size = size_of::<RID_DEVICE_INFO>() as u32;
    let mut info = RID_DEVICE_INFO { cbSize: size, ..Default::default() };
    // SAFETY: `info` is a writable RID_DEVICE_INFO of the size passed in `size`.
    let read = unsafe {
        GetRawInputDeviceInfoW(device, RIDI_DEVICEINFO, (&raw mut info).cast(), &mut size)
    };
    if read == u32::MAX || read == 0 || info.dwType != RIM_TYPEHID {
        return None;
    }
    // SAFETY: dwType says that the HID member of the union is the active one.
    let hid = unsafe { info.Anonymous.hid };
    VENDORS.contains(&hid.dwVendorId).then_some(hid.dwProductId)
}

fn read(
    handle: LPARAM,
    packet: &mut [u64; PACKET_WORDS],
    known: &mut Option<(isize, Option<u32>)>,
    sink: &mut impl FnMut(Packet<'_>),
) {
    let mut size = size_of_val(packet) as u32;
    // SAFETY: `packet` is writable, 8-byte aligned as RAWINPUT needs, and `size` is its length.
    let copied = unsafe {
        GetRawInputData(
            handle as HRAWINPUT, RID_INPUT, packet.as_mut_ptr().cast(), &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if copied == u32::MAX || (copied as usize) < size_of::<RAWINPUTHEADER>() + 8 {
        return;
    }
    let raw: *const RAWINPUT = packet.as_ptr().cast();
    // SAFETY: the header was written by the call above; fields are read through the raw pointer
    // because a short HID packet can end before size_of::<RAWINPUT>().
    let (kind, device) = unsafe { ((*raw).header.dwType, (*raw).header.hDevice) };
    if kind != RIM_TYPEHID {
        return;
    }
    let product = match *known {
        Some((last, product)) if last == device as isize => product,
        _ => {
            let product = product(device);
            *known = Some((device as isize, product));
            product
        }
    };
    let Some(product) = product else { return };
    // SAFETY: both counters lie inside the copied bytes, which was checked above.
    let (length, count, start) = unsafe {
        let hid = &raw const (*raw).data.hid;
        (
            (*hid).dwSizeHid as usize,
            (*hid).dwCount as usize,
            (&raw const (*hid).bRawData) as usize - raw as usize,
        )
    };
    if length == 0 || start > copied as usize {
        return;
    }
    // SAFETY: the array is initialized plain data and `copied` never exceeds its size.
    let bytes = unsafe { std::slice::from_raw_parts(packet.as_ptr().cast::<u8>(), copied as usize) };
    for data in bytes[start..].chunks_exact(length).take(count) {
        sink(Packet::Report { product, data });
    }
}
