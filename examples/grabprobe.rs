//! Probe X11 grab behaviour for the "grab on root before map" design.
//!
//! `probe` verifies that keyboard/pointer grabs on the *unmapped* lock
//! window are refused with `GrabStatus::NOT_VIEWABLE`, while the same grabs
//! on `root` (confine_to = root) succeed, and that with `root` grabbed
//! (owner_events = false) XTEST-injected keyboard/pointer events are
//! delivered to `root` while a focused sentinel window sees nothing.
//!
//! `hold <MS>` grabs keyboard and pointer on `root` for <MS> milliseconds,
//! then releases them (contention testing for the lock script).

use std::error::Error;
use std::thread::sleep;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;

/// 1x1 fully transparent cursor, copied from src/lock.rs.
fn blank_cursor<C: Connection>(conn: &C, root: Window) -> Result<Cursor, Box<dyn Error>> {
    let pix = conn.generate_id()?;
    conn.create_pixmap(1, pix, root, 1, 1)?;
    let gc = conn.generate_id()?;
    conn.create_gc(gc, pix, &CreateGCAux::new().foreground(0))?;
    conn.poly_fill_rectangle(
        pix,
        gc,
        &[Rectangle {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        }],
    )?;
    let cur = conn.generate_id()?;
    conn.create_cursor(cur, pix, pix, 0, 0, 0, 0, 0, 0, 0, 0)?;
    conn.free_gc(gc)?;
    conn.free_pixmap(pix)?;
    Ok(cur)
}

fn expect_status(name: &str, got: GrabStatus, want: GrabStatus) -> Result<(), Box<dyn Error>> {
    println!("{name}: {got:?} (want {want:?})");
    if got == want {
        Ok(())
    } else {
        Err(format!("unexpected status for {name}: got {got:?}, want {want:?}").into())
    }
}

fn grab_kbd<C: Connection>(conn: &C, grab_window: Window) -> Result<GrabStatus, Box<dyn Error>> {
    Ok(conn
        .grab_keyboard(
            false,
            grab_window,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )?
        .reply()?
        .status)
}

fn grab_ptr<C: Connection>(
    conn: &C,
    grab_window: Window,
    confine_to: Window,
    cursor: Cursor,
) -> Result<GrabStatus, Box<dyn Error>> {
    let mask = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
    Ok(conn
        .grab_pointer(
            false,
            grab_window,
            mask,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            confine_to,
            cursor,
            x11rb::CURRENT_TIME,
        )?
        .reply()?
        .status)
}

/// The mask `root` needs while the grabs are held, on top of the structure
/// event selection the locker already makes.
fn root_input_mask() -> EventMask {
    EventMask::STRUCTURE_NOTIFY
        | EventMask::SUBSTRUCTURE_NOTIFY
        | EventMask::KEY_PRESS
        | EventMask::KEY_RELEASE
        | EventMask::BUTTON_PRESS
        | EventMask::BUTTON_RELEASE
        | EventMask::POINTER_MOTION
}

/// Restores only this connection's root event mask when the guard goes out
/// of scope. `GetWindowAttributesReply::your_event_mask` is the mask for the
/// calling client, not the masks belonging to other clients.
struct RootEventMaskGuard<'a, C: Connection> {
    conn: &'a C,
    root: Window,
    previous: EventMask,
    active: bool,
}

impl<C: Connection> RootEventMaskGuard<'_, C> {
    fn set(&self, mask: EventMask) -> Result<(), Box<dyn Error>> {
        self.conn.change_window_attributes(
            self.root,
            &ChangeWindowAttributesAux::new().event_mask(mask),
        )?;
        Ok(())
    }

    fn restore(mut self) -> Result<(), Box<dyn Error>> {
        self.set(self.previous)?;
        self.conn.flush()?;
        self.active = false;
        Ok(())
    }
}

impl<C: Connection> Drop for RootEventMaskGuard<'_, C> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let result = self.set(self.previous).and_then(|()| {
            self.conn
                .flush()
                .map_err(|e| -> Box<dyn Error> { e.into() })
        });
        if let Err(e) = result {
            eprintln!("grabprobe: could not restore root event mask: {e}");
        }
    }
}

fn select_root_input<'a, C: Connection>(
    conn: &'a C,
    root: Window,
) -> Result<RootEventMaskGuard<'a, C>, Box<dyn Error>> {
    let previous = conn.get_window_attributes(root)?.reply()?.your_event_mask;
    let guard = RootEventMaskGuard {
        conn,
        root,
        previous,
        active: true,
    };
    // Keep any other events this client already selected, while guaranteeing
    // the structure and input events needed during the grabs.
    guard.set(previous | root_input_mask())?;
    conn.flush()?;
    Ok(guard)
}

/// Find a keycode with any nonzero keysym, without assuming a particular
/// keyboard layout. Query in protocol-sized chunks so the full u8 keycode
/// range cannot overflow the GetKeyboardMapping count calculation.
fn find_xtest_keycode<C: Connection>(conn: &C) -> Result<u8, Box<dyn Error>> {
    let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let mut first = u16::from(min);
    let last = u16::from(max);
    while first <= last {
        let count = u8::try_from((last - first + 1).min(u16::from(u8::MAX)))?;
        let km = conn
            .get_keyboard_mapping(u8::try_from(first)?, count)?
            .reply()?;
        let per = usize::from(km.keysyms_per_keycode);
        if per == 0 {
            return Err("server reported zero keysyms per keycode".into());
        }
        if let Some(offset) = km
            .keysyms
            .chunks_exact(per)
            .position(|keysyms| keysyms.iter().any(|&keysym| keysym != 0))
        {
            let code = first + u16::try_from(offset)?;
            if code <= last {
                return Ok(u8::try_from(code)?);
            }
        }
        first += u16::from(count);
    }
    Err("no keycode with a nonzero keysym".into())
}

struct ProbeWindow<'a, C: Connection> {
    conn: &'a C,
    id: Option<Window>,
}

impl<C: Connection> ProbeWindow<'_, C> {
    fn destroy(&mut self) -> Result<(), Box<dyn Error>> {
        if let Some(id) = self.id.take() {
            self.conn.destroy_window(id)?;
            self.conn.flush()?;
        }
        Ok(())
    }
}

impl<C: Connection> Drop for ProbeWindow<'_, C> {
    fn drop(&mut self) {
        let _ = self.destroy();
    }
}

fn probe() -> Result<(), Box<dyn Error>> {
    let (conn, sn) = x11rb::connect(None)?;
    let screen = conn.setup().roots[sn].clone();
    let root = screen.root;

    // Sentinel: mapped, focused, listening for all input. It must see
    // nothing while `root` is grabbed.
    let sentinel = conn.generate_id()?;
    conn.create_window(
        screen.root_depth,
        sentinel,
        root,
        0,
        0,
        200,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .background_pixel(screen.black_pixel)
            .event_mask(
                EventMask::KEY_PRESS
                    | EventMask::KEY_RELEASE
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION,
            ),
    )?;
    let mut sentinel_guard = ProbeWindow {
        conn: &conn,
        id: Some(sentinel),
    };
    conn.map_window(sentinel)?;
    conn.set_input_focus(InputFocus::PARENT, sentinel, x11rb::CURRENT_TIME)?;

    // The lock window shape from src/lock.rs, deliberately left unmapped.
    let probe_win = conn.generate_id()?;
    let blank = blank_cursor(&conn, root)?;
    conn.create_window(
        screen.root_depth,
        probe_win,
        root,
        0,
        0,
        screen.width_in_pixels,
        screen.height_in_pixels,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(screen.black_pixel)
            .event_mask(
                EventMask::EXPOSURE
                    | EventMask::KEY_PRESS
                    | EventMask::KEY_RELEASE
                    | EventMask::VISIBILITY_CHANGE
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION,
            )
            .cursor(blank),
    )?;

    let mut probe_guard = ProbeWindow {
        conn: &conn,
        id: Some(probe_win),
    };

    // Unmapped window: both grabs must be refused as NOT_VIEWABLE.
    expect_status(
        "grab_keyboard(unmapped)",
        grab_kbd(&conn, probe_win)?,
        GrabStatus::NOT_VIEWABLE,
    )?;
    expect_status(
        "grab_pointer(unmapped)",
        grab_ptr(&conn, probe_win, probe_win, blank)?,
        GrabStatus::NOT_VIEWABLE,
    )?;

    let root_mask = select_root_input(&conn, root)?;

    // root: both grabs must succeed (confine_to = root).
    expect_status(
        "grab_keyboard(root)",
        grab_kbd(&conn, root)?,
        GrabStatus::SUCCESS,
    )?;
    expect_status(
        "grab_pointer(root)",
        grab_ptr(&conn, root, root, blank)?,
        GrabStatus::SUCCESS,
    )?;

    // Drop anything queued before the grabs so only injected events count.
    while conn.poll_for_event()?.is_some() {}
    conn.flush()?;

    // Inject keyboard/pointer input through XTEST while root is grabbed.
    let code = find_xtest_keycode(&conn)?;
    conn.xtest_fake_input(KEY_PRESS_EVENT, code, 0, root, 0, 0, 0)?;
    conn.xtest_fake_input(KEY_RELEASE_EVENT, code, 0, root, 0, 0, 0)?;
    conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, root, 100, 100, 0)?;
    conn.xtest_fake_input(BUTTON_PRESS_EVENT, 1, 0, root, 100, 100, 0)?;
    // Move again so the motion event is not compressed away.
    conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, root, 150, 150, 0)?;
    conn.xtest_fake_input(BUTTON_RELEASE_EVENT, 1, 0, root, 150, 150, 0)?;
    conn.flush()?;
    sleep(Duration::from_millis(200));

    let mut root_kp = 0u32;
    let mut root_kr = 0u32;
    let mut root_bp = 0u32;
    let mut root_br = 0u32;
    let mut root_mn = 0u32;
    let mut sent_kp = 0u32;
    let mut sent_kr = 0u32;
    let mut sent_bp = 0u32;
    let mut sent_br = 0u32;
    let mut sent_mn = 0u32;
    let mut seen = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match conn.poll_for_event()? {
            Some(ev) => {
                seen = true;
                match ev {
                    Event::KeyPress(e) => {
                        if e.event == root {
                            root_kp += 1;
                        } else if e.event == sentinel {
                            sent_kp += 1;
                        }
                    }
                    Event::KeyRelease(e) => {
                        if e.event == root {
                            root_kr += 1;
                        } else if e.event == sentinel {
                            sent_kr += 1;
                        }
                    }
                    Event::ButtonPress(e) => {
                        if e.event == root {
                            root_bp += 1;
                        } else if e.event == sentinel {
                            sent_bp += 1;
                        }
                    }
                    Event::ButtonRelease(e) => {
                        if e.event == root {
                            root_br += 1;
                        } else if e.event == sentinel {
                            sent_br += 1;
                        }
                    }
                    Event::MotionNotify(e) => {
                        if e.event == root {
                            root_mn += 1;
                        } else if e.event == sentinel {
                            sent_mn += 1;
                        }
                    }
                    _ => {}
                }
            }
            None => {
                if !seen && Instant::now() < deadline {
                    sleep(Duration::from_millis(10));
                } else {
                    break;
                }
            }
        }
    }

    println!(
        "root events: key_press={root_kp} key_release={root_kr} \
         button_press={root_bp} button_release={root_br} motion={root_mn}"
    );
    println!(
        "sentinel events: key_press={sent_kp} key_release={sent_kr} \
         button_press={sent_bp} button_release={sent_br} motion={sent_mn}"
    );
    let delivery_result = (|| -> Result<(), Box<dyn Error>> {
        if root_kp < 1 || root_bp < 1 || root_mn < 1 {
            return Err("XTEST events were not delivered to root during the grab".into());
        }
        if sent_kp + sent_kr + sent_bp + sent_br + sent_mn != 0 {
            return Err("focused sentinel received events during the root grab".into());
        }
        Ok(())
    })();

    // Release the grabs before restoring the mask, including when the
    // delivery assertions failed. The guard also restores on earlier errors.
    conn.ungrab_keyboard(x11rb::CURRENT_TIME)?;
    conn.ungrab_pointer(x11rb::CURRENT_TIME)?;
    conn.flush()?;
    delivery_result?;
    probe_guard.destroy()?;
    sentinel_guard.destroy()?;
    root_mask.restore()?;
    Ok(())
}

fn hold(ms: u64) -> Result<(), Box<dyn Error>> {
    let (conn, sn) = x11rb::connect(None)?;
    let screen = conn.setup().roots[sn].clone();
    let root = screen.root;
    let blank = blank_cursor(&conn, root)?;
    let root_mask = select_root_input(&conn, root)?;
    expect_status(
        "hold grab_keyboard",
        grab_kbd(&conn, root)?,
        GrabStatus::SUCCESS,
    )?;
    expect_status(
        "hold grab_pointer",
        grab_ptr(&conn, root, root, blank)?,
        GrabStatus::SUCCESS,
    )?;
    sleep(Duration::from_millis(ms));
    conn.ungrab_keyboard(x11rb::CURRENT_TIME)?;
    conn.ungrab_pointer(x11rb::CURRENT_TIME)?;
    conn.flush()?;
    root_mask.restore()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "probe" => probe(),
        [cmd, ms] if cmd == "hold" => hold(ms.parse::<u64>()?),
        _ => Err("usage: grabprobe probe | hold <MS>".into()),
    }
}
