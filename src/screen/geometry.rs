use super::{Result, INVALID, STALE, TTL};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize, PartialEq)]
pub(super) struct Window {
    pub address: String,
    pub monitor: u32,
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub hidden: bool,
    visible: Option<bool>,
    #[serde(rename = "stableId")]
    stable_id: Option<String>,
    mapped: bool,
    workspace: Workspace,
    pid: u32,
}

#[derive(Deserialize, PartialEq)]
struct Workspace {
    #[serde(default, deserialize_with = "present")]
    id: Option<i64>,
    #[serde(default, deserialize_with = "present")]
    address: Option<String>,
    #[serde(rename = "type", default, deserialize_with = "present")]
    kind: Option<String>,
}

// Only an omitted field selects a different IPC format, never an explicit null.
fn present<'de, D, T>(data: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(data).map(Some)
}

impl Workspace {
    fn valid(&self) -> bool {
        match (self.id, self.kind.as_deref(), self.address.as_deref()) {
            // Before 0.57, named and special workspaces had negative IDs.
            (Some(id), None, None) => id != -1 && id != 0,
            (Some(id), Some("normal"), Some(address)) => {
                id > 0 && id <= i64::from(u32::MAX) && address == id.to_string()
            }
            (None, Some("normal"), Some(address)) => {
                !address.trim().is_empty() && !address.bytes().all(|b| b.is_ascii_digit())
            }
            (None, Some("special"), Some(address)) => address
                .strip_prefix("special:")
                .is_some_and(|name| !name.trim().is_empty()),
            _ => false,
        }
    }
}

#[derive(Deserialize, PartialEq)]
pub(super) struct Output {
    id: u32,
    name: String,
    #[serde(rename = "dpmsStatus")]
    awake: bool,
    pub x: i32,
    pub y: i32,
    width: u32,
    height: u32,
    pub scale: f64,
    pub transform: u8,
}

impl Output {
    pub fn bounds(&self) -> Result<[i32; 4]> {
        if self.transform > 7 || !(0.25..=8.0).contains(&self.scale) {
            return Err(INVALID);
        }
        let logical = |n: u32| (f64::from(n) / self.scale).round() as i32;
        let (mut w, mut h) = (logical(self.width), logical(self.height));
        if self.transform % 2 == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        if !(1..=32768).contains(&w) || !(1..=32768).contains(&h) {
            return Err(INVALID);
        }
        self.x.checked_add(w).ok_or(INVALID)?;
        self.y.checked_add(h).ok_or(INVALID)?;
        Ok([self.x, self.y, w, h])
    }
}

#[derive(Deserialize, PartialEq)]
pub(super) struct Cursor {
    pub x: i32,
    pub y: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Highlight {
    pub frame_id: String,
    pub monitor_id: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub label: String,
}

#[derive(PartialEq)]
pub(super) struct Scene {
    pub window: Window,
    pub outputs: Vec<Output>,
    pub cursor: Cursor,
    index: usize,
}

impl Scene {
    pub fn new(window: Window, outputs: Vec<Output>, cursor: Cursor) -> Result<Self> {
        let [x, y] = window.at;
        let [w, h] = window.size;
        if window.hidden
            || window.visible == Some(false)
            || !window.mapped
            || window.address.is_empty()
            || !window.workspace.valid()
            || window.pid == 0
            || w < 1
            || h < 1
            || i64::from(w) * i64::from(h) > 16_777_216
        {
            return Err(INVALID);
        }
        let right = x.checked_add(w).ok_or(INVALID)?;
        let bottom = y.checked_add(h).ok_or(INVALID)?;
        let mut index = None;
        for (i, output) in outputs.iter().enumerate() {
            let [left, top, width, height] = output.bounds()?;
            if output.id == window.monitor {
                if index.is_some()
                    || !output.awake
                    || x < left
                    || y < top
                    || right > left + width
                    || bottom > top + height
                {
                    return Err(INVALID);
                }
                index = Some(i);
            } else if x < left + width && y < top + height && left < right && top < bottom {
                return Err(INVALID);
            }
        }
        Ok(Self {
            window,
            outputs,
            cursor,
            index: index.ok_or(INVALID)?,
        })
    }

    pub fn output(&self) -> &Output {
        &self.outputs[self.index]
    }

    pub fn cursor_in_frame(&self) -> Option<[i32; 2]> {
        let [left, top] = self.window.at;
        let [w, h] = self.window.size;
        let x = self.cursor.x.checked_sub(left)?;
        let y = self.cursor.y.checked_sub(top)?;
        ((0..w).contains(&x) && (0..h).contains(&y)).then_some([x, y])
    }

    pub fn check(&self, current: &Self, age: Duration) -> Result<()> {
        (self == current && age < TTL).then_some(()).ok_or(STALE)
    }

    pub fn place(&self, mark: &Highlight, frame_id: &str) -> Result<[i32; 4]> {
        if mark.frame_id != frame_id || mark.monitor_id != self.window.monitor {
            return Err(STALE);
        }
        let [w, h] = self.window.size;
        if mark.width <= 0
            || mark.height <= 0
            || mark.x < 0
            || mark.y < 0
            || mark.x > w - mark.width
            || mark.y > h - mark.height
            || mark.label.chars().count() > 48
            || mark.label.chars().any(char::is_control)
        {
            return Err(INVALID);
        }
        let [x, y] = self.window.at;
        let output = self.output();
        Ok([
            x - output.x + mark.x,
            y - output.y + mark.y,
            mark.width,
            mark.height,
        ])
    }
}
