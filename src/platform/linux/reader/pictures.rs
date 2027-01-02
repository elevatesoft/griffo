use std::{
    collections::{HashMap, VecDeque},
    ffi::CString,
    ptr,
};

use gdk4_sys as gdk;
use gtk4_sys as gtk;

use crate::document::flow::{Image, Picture};

const CACHE_BYTES: usize = 128 * 1024 * 1024;
const CACHE_ITEMS: usize = 64;
const PX: f64 = 96. / 72.;

pub(super) struct Slot {
    offset: usize,
    image: Image,
    picture: *mut gtk::GtkPicture,
    frame: *mut gtk::GtkWidget,
    alt: *mut gtk::GtkWidget,
    cap: Option<f64>,
    failed: bool,
}

struct Texture {
    ptr: *mut gdk::GdkTexture,
    bytes: usize,
}

impl Drop for Texture {
    fn drop(&mut self) {
        unsafe { gobject_sys::g_object_unref(self.ptr.cast()) }
    }
}

#[derive(Default)]
pub(super) struct Pictures {
    slots: Vec<Slot>,
    cache: HashMap<(usize, usize), Texture>,
    active: Vec<usize>,
    pending: VecDeque<usize>,
}

impl Pictures {
    pub unsafe fn add(
        &mut self,
        offset: usize,
        image: Image,
        column: i32,
        cap: Option<f64>,
    ) -> *mut gtk::GtkWidget {
        unsafe {
            let frame = gtk::gtk_overlay_new();
            let picture = gtk::gtk_picture_new().cast::<gtk::GtkPicture>();
            gtk::gtk_picture_set_can_shrink(picture, 1);
            gtk::gtk_picture_set_content_fit(picture, gtk::GTK_CONTENT_FIT_CONTAIN);
            let alternative = image.alt.as_deref().unwrap_or("Picture");
            let text = CString::new(alternative).unwrap_or_default();
            let alt = gtk::gtk_label_new(text.as_ptr());
            gtk::gtk_label_set_wrap(alt.cast(), 1);
            gtk::gtk_label_set_wrap_mode(alt.cast(), pango_sys::PANGO_WRAP_WORD_CHAR);
            gtk::gtk_label_set_ellipsize(alt.cast(), pango_sys::PANGO_ELLIPSIZE_END);
            gtk::gtk_label_set_lines(alt.cast(), 3);
            gtk::gtk_widget_set_visible(alt, 0);
            gtk::gtk_picture_set_alternative_text(picture, text.as_ptr());
            gtk::gtk_overlay_set_child(frame.cast(), picture.cast());
            gtk::gtk_overlay_add_overlay(frame.cast(), alt);
            gtk::gtk_widget_set_can_target(frame, 0);
            let slot = Slot {
                offset,
                image,
                picture,
                frame,
                alt,
                cap,
                failed: false,
            };
            slot.resize(column);
            self.slots.push(slot);
            frame
        }
    }

    pub unsafe fn resize(&self, column: i32) {
        for slot in &self.slots {
            unsafe { slot.resize(column) };
        }
    }

    pub unsafe fn viewport(&mut self, from: usize, to: usize, center: usize) -> bool {
        let start = self.slots.partition_point(|slot| slot.offset < from);
        let end = self.slots.partition_point(|slot| slot.offset <= to);
        let focus = self.slots.partition_point(|slot| slot.offset < center);
        let next = nearby(start, end, focus);
        if self.active == next {
            return !self.pending.is_empty();
        }
        unsafe {
            for &index in &self.active {
                if !next.contains(&index) {
                    gtk::gtk_picture_set_paintable(self.slots[index].picture, ptr::null_mut());
                }
            }
            self.cache.retain(|key, _| {
                next.iter()
                    .any(|&at| self.slots[at].image.data.key() == *key)
            });
            self.pending.clear();
            for &index in &next {
                let slot = &self.slots[index];
                if let Some(texture) = self.cache.get(&slot.image.data.key()) {
                    gtk::gtk_picture_set_paintable(slot.picture, texture.ptr.cast());
                } else if !slot.failed {
                    self.pending.push_back(index);
                }
            }
        }
        self.active = next;
        !self.pending.is_empty()
    }

    pub unsafe fn decode_one(&mut self) -> bool {
        unsafe {
            let Some(index) = self.pending.pop_front() else {
                return false;
            };
            let key = self.slots[index].image.data.key();
            if !self.cache.contains_key(&key) {
                if let Some(texture) = decode(&self.slots[index].image.data) {
                    self.retain_texture(index, key, texture);
                } else {
                    let slot = &mut self.slots[index];
                    slot.failed = true;
                    gtk::gtk_widget_set_visible(slot.alt, 1);
                }
            }
            if let Some(texture) = self.cache.get(&key) {
                gtk::gtk_picture_set_paintable(self.slots[index].picture, texture.ptr.cast());
            }
            !self.pending.is_empty()
        }
    }

    unsafe fn retain_texture(&mut self, index: usize, key: (usize, usize), texture: Texture) {
        if texture.bytes > CACHE_BYTES {
            return;
        }
        let used = self
            .cache
            .values()
            .map(|texture| texture.bytes)
            .sum::<usize>();
        let mut available = CACHE_BYTES.saturating_sub(used);
        let priority = self.active.iter().position(|&at| at == index).unwrap_or(0);
        if texture.bytes > available {
            let removable = self.active[priority + 1..]
                .iter()
                .rev()
                .filter_map(|&at| {
                    let key = self.slots[at].image.data.key();
                    (!self.active[..priority]
                        .iter()
                        .any(|&near| self.slots[near].image.data.key() == key))
                    .then_some(key)
                })
                .collect::<Vec<_>>();
            for old in removable {
                if let Some(removed) = self.cache.remove(&old) {
                    available += removed.bytes;
                    for &at in &self.active {
                        if self.slots[at].image.data.key() == old {
                            unsafe {
                                gtk::gtk_picture_set_paintable(
                                    self.slots[at].picture,
                                    ptr::null_mut(),
                                )
                            };
                        }
                    }
                    if texture.bytes <= available {
                        break;
                    }
                }
            }
        }
        if texture.bytes <= available {
            self.cache.insert(key, texture);
        }
    }
}

impl Slot {
    unsafe fn resize(&self, column: i32) {
        let width = self
            .cap
            .map_or(f64::from(column), |share| f64::from(column) * share - 12.);
        let natural = self.image.width * PX;
        let scale = (width.max(1.) / natural.max(1.)).min(1.);
        unsafe {
            gtk::gtk_widget_set_size_request(
                self.frame,
                (natural * scale).round().max(1.) as i32,
                (self.image.height * PX * scale).round().clamp(1., 1600.) as i32,
            );
        }
    }
}

unsafe fn decode(image: &Picture) -> Option<Texture> {
    unsafe {
        let data = image.load()?;
        let bytes = glib_sys::g_bytes_new(data.as_ptr().cast(), data.len());
        let texture = gdk::gdk_texture_new_from_bytes(bytes, ptr::null_mut());
        glib_sys::g_bytes_unref(bytes);
        if texture.is_null() {
            None
        } else {
            let pixel_bytes = match gdk::gdk_texture_get_format(texture) {
                gdk::GDK_MEMORY_R32G32B32_FLOAT
                | gdk::GDK_MEMORY_R32G32B32A32_FLOAT
                | gdk::GDK_MEMORY_R32G32B32A32_FLOAT_PREMULTIPLIED => 16,
                gdk::GDK_MEMORY_R16G16B16
                | gdk::GDK_MEMORY_R16G16B16A16
                | gdk::GDK_MEMORY_R16G16B16A16_PREMULTIPLIED
                | gdk::GDK_MEMORY_R16G16B16_FLOAT
                | gdk::GDK_MEMORY_R16G16B16A16_FLOAT
                | gdk::GDK_MEMORY_R16G16B16A16_FLOAT_PREMULTIPLIED => 8,
                _ => 4,
            };
            let bytes = gdk::gdk_texture_get_width(texture) as usize
                * gdk::gdk_texture_get_height(texture) as usize
                * pixel_bytes;
            Some(Texture {
                ptr: texture,
                bytes,
            })
        }
    }
}

fn nearby(start: usize, end: usize, focus: usize) -> Vec<usize> {
    let mut left = focus.clamp(start, end);
    let mut right = left;
    let mut slots = Vec::new();
    while slots.len() < CACHE_ITEMS && (left > start || right < end) {
        if right < end {
            slots.push(right);
            right += 1;
        }
        if left > start && slots.len() < CACHE_ITEMS {
            left -= 1;
            slots.push(left);
        }
    }
    slots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefetch_only_keeps_nearby_pictures_under_the_item_limit() {
        assert_eq!(nearby(30, 35, 32), [32, 31, 33, 30, 34]);
        let many = nearby(100, 1000, 500);
        assert_eq!(many.len(), CACHE_ITEMS);
        assert!(many.iter().all(|index| (468..532).contains(index)));
        assert!(nearby(3, 3, 0).is_empty());
    }
}
