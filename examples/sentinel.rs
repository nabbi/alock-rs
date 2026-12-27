//! Focused sentinel window for the "grab on root before map" verification.
//!
//! Usage: `sentinel <LOG-FILE>`
//!
//! Maps a small window on `root`, takes input focus, selects
//! KEY_PRESS | KEY_RELEASE | BUTTON_PRESS | BUTTON_RELEASE | POINTER_MOTION,
//! and appends one line per received event to <LOG-FILE>, flushing after
//! every write. Runs until killed. `scripts/check-lock-xvfb.sh` uses it to
//! prove that no input reaches a focused window while the locker holds its
//! grabs on `root`: after the lock starts, the log must stay empty.

use std::error::Error;
use std::fs::OpenOptions;
use std::io::Write;
use std::thread::sleep;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;

/// The input event mask the sentinel selects (same set `root` gets while
/// the locker's grabs are held).
fn sentinel_input_mask() -> EventMask {
    EventMask::KEY_PRESS
        | EventMask::KEY_RELEASE
        | EventMask::BUTTON_PRESS
        | EventMask::BUTTON_RELEASE
        | EventMask::POINTER_MOTION
}

/// Append one line describing the event, then flush so the log is readable
/// while the sentinel keeps running.
fn log_event(file: &mut std::fs::File, event: &Event) -> Result<(), Box<dyn Error>> {
    let line = match event {
        Event::KeyPress(e) => format!(
            "KeyPress keycode={} root=({},{}) time={}\n",
            e.detail, e.root_x, e.root_y, e.time
        ),
        Event::KeyRelease(e) => format!(
            "KeyRelease keycode={} root=({},{}) time={}\n",
            e.detail, e.root_x, e.root_y, e.time
        ),
        Event::ButtonPress(e) => format!(
            "ButtonPress button={} root=({},{}) time={}\n",
            e.detail, e.root_x, e.root_y, e.time
        ),
        Event::ButtonRelease(e) => format!(
            "ButtonRelease button={} root=({},{}) time={}\n",
            e.detail, e.root_x, e.root_y, e.time
        ),
        Event::MotionNotify(e) => format!(
            "MotionNotify root=({},{}) time={}\n",
            e.root_x, e.root_y, e.time
        ),
        _ => return Ok(()),
    };
    file.write_all(line.as_bytes())?;
    file.flush()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [log_path] = args.as_slice() else {
        return Err("usage: sentinel <LOG-FILE>".into());
    };

    let (conn, sn) = x11rb::connect(None)?;
    let screen = conn.setup().roots[sn].clone();
    let root = screen.root;

    let win = conn.generate_id()?;
    conn.create_window(
        screen.root_depth,
        win,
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
            .event_mask(sentinel_input_mask()),
    )?;
    conn.map_window(win)?;
    conn.set_input_focus(InputFocus::PARENT, win, x11rb::CURRENT_TIME)?;
    conn.flush()?;

    // Append so a log truncated by the test script between runs is honored;
    // the file handle keeps working because append mode seeks to the end.
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;

    loop {
        match conn.poll_for_event()? {
            Some(ev) => log_event(&mut file, &ev)?,
            None => sleep(Duration::from_millis(10)),
        }
    }
}
