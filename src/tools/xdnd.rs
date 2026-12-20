//! Dropping files on the window: the receiving side of the XDND protocol
//! (version 5). File managers offer `text/uri-list`; the window accepts a
//! copy, reads the list and tells the source it is done.
use std::path::PathBuf;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub struct Xdnd {
    aware: Atom,
    enter: Atom,
    position: Atom,
    status: Atom,
    leave: Atom,
    drop: Atom,
    finished: Atom,
    selection: Atom,
    action_copy: Atom,
    uri_list: Atom,
    property: Atom,
    source: Option<Window>,
    /// Something is dragged over the window.
    pub hovering: bool,
}

fn atom(c: &RustConnection, name: &str) -> Result<Atom, String> {
    Ok(c.intern_atom(false, name.as_bytes())
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .atom)
}

impl Xdnd {
    pub fn new(c: &RustConnection, win: Window) -> Result<Self, String> {
        let x = Self {
            aware: atom(c, "XdndAware")?,
            enter: atom(c, "XdndEnter")?,
            position: atom(c, "XdndPosition")?,
            status: atom(c, "XdndStatus")?,
            leave: atom(c, "XdndLeave")?,
            drop: atom(c, "XdndDrop")?,
            finished: atom(c, "XdndFinished")?,
            selection: atom(c, "XdndSelection")?,
            action_copy: atom(c, "XdndActionCopy")?,
            uri_list: atom(c, "text/uri-list")?,
            property: atom(c, "NIRUCLIP_DROP")?,
            source: None,
            hovering: false,
        };
        let _ = c.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[5]);
        Ok(x)
    }

    fn send(&self, c: &RustConnection, to: Window, kind: Atom, data: [u32; 5]) {
        let ev = ClientMessageEvent::new(32, to, kind, data);
        let _ = c.send_event(false, to, EventMask::NO_EVENT, ev);
        let _ = c.flush();
    }

    /// A client message; true when it belonged to a drag.
    pub fn client_message(
        &mut self,
        c: &RustConnection,
        win: Window,
        e: &ClientMessageEvent,
    ) -> bool {
        let d = e.data.as_data32();
        if e.type_ == self.enter {
            self.source = Some(d[0]);
            self.hovering = true;
        } else if e.type_ == self.position {
            self.source = Some(d[0]);
            self.hovering = true;
            // Accept, and keep sending positions; a copy.
            self.send(c, d[0], self.status, [win, 3, 0, 0, self.action_copy]);
        } else if e.type_ == self.leave {
            self.hovering = false;
            self.source = None;
        } else if e.type_ == self.drop {
            self.source = Some(d[0]);
            let time = if d[2] == 0 { x11rb::CURRENT_TIME } else { d[2] };
            let _ = c.convert_selection(win, self.selection, self.uri_list, self.property, time);
            let _ = c.flush();
        } else {
            return false;
        }
        true
    }

    /// The dropped files once the source has sent them.
    pub fn selection_notify(
        &mut self,
        c: &RustConnection,
        win: Window,
        e: &SelectionNotifyEvent,
    ) -> Option<Vec<PathBuf>> {
        if e.selection != self.selection {
            return None;
        }
        self.hovering = false;
        let mut files = Vec::new();
        if e.property != x11rb::NONE {
            if let Ok(r) = c
                .get_property(true, win, self.property, AtomEnum::ANY, 0, 1 << 20)
                .map_err(|_| ())
                .and_then(|cookie| cookie.reply().map_err(|_| ()))
            {
                files = parse_uri_list(&String::from_utf8_lossy(&r.value));
            }
        }
        if let Some(source) = self.source.take() {
            let ok = u32::from(!files.is_empty());
            self.send(c, source, self.finished, [win, ok, self.action_copy, 0, 0]);
        }
        Some(files)
    }
}

/// `file://` lines of a uri-list as paths (percent-escapes decoded).
pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let rest = l.strip_prefix("file://")?;
            // file://host/path: the path starts at the first slash.
            let path = &rest[rest.find('/')?..];
            Some(PathBuf::from(percent_decode(path)))
        })
        .collect()
}

fn percent_decode(s: &str) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    std::ffi::OsString::from_vec(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists_become_paths() {
        let l = "# comment\r\nfile:///home/a/My%20Film.mkv\r\nfile://host/v/b%C3%A5t.mp4\nhttp://x/y\nfile:///c%2\n";
        assert_eq!(
            parse_uri_list(l),
            vec![
                PathBuf::from("/home/a/My Film.mkv"),
                PathBuf::from("/v/båt.mp4"),
                PathBuf::from("/c%2"),
            ]
        );
    }
}
