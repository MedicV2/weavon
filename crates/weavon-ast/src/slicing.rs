//! Checked indexing with one panic location per method. String ranges also
//! share the code that checks UTF-8 boundaries.

use std::cell::{Ref, RefCell, RefMut};
use std::slice::SliceIndex;

pub trait SliceExt {
    fn at<I: SliceIndex<Self>>(&self, index: I) -> &I::Output;

    fn at_mut<I: SliceIndex<Self>>(&mut self, index: I) -> &mut I::Output;

    #[inline]
    fn copy_at<I: SliceIndex<Self>>(&self, index: I) -> I::Output
    where
        I::Output: Copy,
    {
        *self.at(index)
    }
}

impl SliceExt for str {
    #[inline(never)]
    fn at<I: SliceIndex<Self>>(&self, index: I) -> &I::Output {
        &self[index]
    }

    #[inline(never)]
    fn at_mut<I: SliceIndex<Self>>(&mut self, index: I) -> &mut I::Output {
        &mut self[index]
    }
}

impl<T> SliceExt for [T] {
    #[inline]
    fn at<I: SliceIndex<Self>>(&self, index: I) -> &I::Output {
        &self[index]
    }

    #[inline]
    fn at_mut<I: SliceIndex<Self>>(&mut self, index: I) -> &mut I::Output {
        &mut self[index]
    }
}

pub trait EditExt {
    type Item;

    fn insert_at(&mut self, pos: usize, item: Self::Item);
    fn remove_at(&mut self, pos: usize) -> Self::Item;
    fn split_from(&mut self, pos: usize) -> Self;
    fn truncate_at(&mut self, len: usize);
}

impl<T> EditExt for Vec<T> {
    type Item = T;

    #[inline]
    fn insert_at(&mut self, pos: usize, item: T) {
        self.insert(pos, item);
    }

    #[inline]
    fn remove_at(&mut self, pos: usize) -> T {
        self.remove(pos)
    }

    #[inline]
    fn split_from(&mut self, pos: usize) -> Self {
        self.split_off(pos)
    }

    #[inline]
    fn truncate_at(&mut self, len: usize) {
        self.truncate(len);
    }
}

impl EditExt for String {
    type Item = char;

    #[inline(never)]
    fn insert_at(&mut self, pos: usize, item: char) {
        self.insert(pos, item);
    }

    #[inline(never)]
    fn remove_at(&mut self, pos: usize) -> char {
        self.remove(pos)
    }

    #[inline(never)]
    fn split_from(&mut self, pos: usize) -> Self {
        self.split_off(pos)
    }

    #[inline(never)]
    fn truncate_at(&mut self, len: usize) {
        self.truncate(len);
    }
}

pub trait CellExt<T> {
    fn read_ref(&self) -> Ref<'_, T>;
    fn write_ref(&self) -> RefMut<'_, T>;
}

impl<T> CellExt<T> for RefCell<T> {
    #[inline]
    fn read_ref(&self) -> Ref<'_, T> {
        self.borrow()
    }

    #[inline]
    fn write_ref(&self) -> RefMut<'_, T> {
        self.borrow_mut()
    }
}

pub trait CopyExt<T> {
    fn copy_all(&mut self, src: &[T]);
}

impl<T: Copy> CopyExt<T> for [T] {
    #[inline]
    fn copy_all(&mut self, src: &[T]) {
        self.copy_from_slice(src);
    }
}

#[cfg(test)]
mod tests {
    use super::{CellExt as _, CopyExt as _, EditExt as _, SliceExt as _};
    use std::cell::RefCell;

    #[test]
    fn checked_edits_preserve_elements_and_utf8_boundaries() {
        let mut text = String::from("ab");
        text.insert_at(1, 'π');
        assert_eq!(text.split_from(3), "b");
        assert_eq!(text.remove_at(1), 'π');
        text.truncate_at(0);
        assert!(text.is_empty());
        let mut values = vec![1, 3];
        values.insert_at(1, 2);
        assert_eq!(values.remove_at(0), 1);
        values.copy_all(&[8, 9]);
        assert_eq!(values.split_from(1), vec![9]);
        assert_eq!(values, vec![8]);
    }

    #[test]
    fn cell_guards_enforce_exclusive_access() {
        let cell = RefCell::new(5);
        let mut guard = cell.write_ref();
        assert!(cell.try_borrow().is_err());
        *guard += 1;
        drop(guard);
        assert_eq!(*cell.read_ref(), 6);
    }

    #[test]
    fn ranges_borrow_the_original_storage() {
        let mut text = String::from("aπb");
        assert_eq!(text.at(1..3), "π");
        text.at_mut(3..).make_ascii_uppercase();
        assert_eq!(text, "aπB");
        let mut values = [4, 5, 6];
        values.at_mut(..=1).reverse();
        assert_eq!(values.copy_at(0), 5);
        assert_eq!(values.at(1..), &[4, 6]);
    }

    #[test]
    #[should_panic(expected = "char boundary")]
    fn rejects_an_index_inside_a_character() {
        let _ = "π".at(..1);
    }

    #[test]
    #[should_panic(expected = "index out of bounds")]
    fn rejects_an_index_past_the_last_item() {
        let _ = [1].copy_at(1);
    }
}
