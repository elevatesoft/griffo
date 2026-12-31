use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{
        GetWindowRect, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    },
};

use crate::reader::motion::Spring;

use super::{Grid, sidebar::WIDTH, work_area};

#[derive(Default)]
pub(super) struct Slide {
    spring: Spring,
    room: Room,
}

#[derive(Default)]
struct Room {
    left: f32,
    right: f32,
}

impl Slide {
    pub fn open(&self) -> bool {
        self.spring.goal > 0.0
    }

    pub fn moving(&self) -> bool {
        self.spring.moving()
    }

    pub fn aim(&mut self, hwnd: HWND, grid: Grid, open: bool) {
        if open && self.spring.at == 0.0 {
            self.room = bounds(hwnd)
                .zip(work_area(hwnd))
                .filter(|_| !unsafe { IsZoomed(hwnd).as_bool() })
                .map_or_else(Room::default, |(frame, work)| {
                    Room::from_space(
                        grid.dip(frame.left - work.left),
                        grid.dip(work.right - frame.right),
                    )
                });
        }
        self.spring.goal = if open { f64::from(WIDTH) } else { 0.0 };
    }

    pub fn step(&mut self, hwnd: HWND, grid: Grid, seconds: f64) -> (f32, bool) {
        let before = self.room.part(grid, self.spring.at as f32);
        let moving = self.spring.advance(seconds);
        let width = (self.spring.at as f32).clamp(0.0, WIDTH);
        let after = self.room.part(grid, width);
        if before != after
            && !unsafe { IsZoomed(hwnd).as_bool() }
            && let Some(frame) = bounds(hwnd)
        {
            let left = frame.left + before.0 - after.0;
            let right = frame.right + after.1 - before.1;
            if right > left {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        left,
                        frame.top,
                        right - left,
                        frame.bottom - frame.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
            }
        }
        (width, moving)
    }
}

impl Room {
    fn from_space(left: f32, right: f32) -> Self {
        let left = left.clamp(0.0, WIDTH);
        Self {
            left,
            right: right.clamp(0.0, WIDTH - left),
        }
    }

    fn part(&self, grid: Grid, width: f32) -> (i32, i32) {
        let progress = width.clamp(0.0, WIDTH) / WIDTH;
        (
            grid.px(self.left * progress),
            grid.px(self.right * progress),
        )
    }
}

fn bounds(hwnd: HWND) -> Option<RECT> {
    let mut frame = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut frame).ok()?;
    }
    Some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_grows_left_before_using_room_on_the_right() {
        let grid = Grid {
            width: 680,
            height: 912,
            dpi: 144,
        };
        let roomy = Room::from_space(300.0, 500.0);
        assert_eq!(roomy.part(grid, 120.0), (180, 0));
        assert_eq!(roomy.part(grid, 240.0), (360, 0));
        let edge = Room::from_space(60.0, 330.0);
        assert_eq!(edge.part(grid, 120.0), (45, 135));
        assert_eq!(edge.part(grid, 240.0), (90, 270));
        assert_eq!(Room::from_space(0.0, 20.0).part(grid, 240.0), (0, 30));
    }
}
