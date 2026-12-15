//! A bounded inline prefix for short-lived work stacks. Only the excess spills
//! to the heap. This matters on firmware where deallocation is a no-op.
use alloc::vec::Vec;

pub(crate) struct Stack<T, const N: usize> {
    prefix: [Option<T>; N],
    used: usize,
    extra: Vec<T>,
}

impl<T, const N: usize> Stack<T, N> {
    pub(crate) fn new() -> Self {
        Self {
            prefix: [const { None }; N],
            used: 0,
            extra: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, value: T) {
        if let Some(slot) = self.prefix.get_mut(self.used) {
            *slot = Some(value);
            self.used += 1;
        } else {
            self.extra.push(value);
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.used + self.extra.len()
    }

    pub(crate) fn last(&self) -> Option<&T> {
        self.extra
            .last()
            .or_else(|| self.prefix.get(self.used.checked_sub(1)?)?.as_ref())
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        if let Some(value) = self.extra.pop() {
            return Some(value);
        }
        self.used = self.used.checked_sub(1)?;
        self.prefix[self.used].take()
    }

    #[cfg(feature = "std")]
    pub(crate) fn take_last(&mut self, n: usize) -> Option<Vec<T>> {
        let mut result = Vec::with_capacity(n);
        for _ in 0..n {
            result.push(self.pop()?);
        }
        result.reverse();
        Some(result)
    }
}

impl<T, const N: usize> Extend<T> for Stack<T, N> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for value in iter {
            self.push(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spill_and_refill_preserve_order() {
        let mut stack = Stack::<_, 2>::new();
        stack.extend([1, 2]);
        assert_eq!(stack.extra.capacity(), 0);
        stack.extend([3, 4]);
        #[cfg(feature = "std")]
        {
            assert_eq!(stack.take_last(3).unwrap(), [2, 3, 4]);
        }
        #[cfg(not(feature = "std"))]
        for i in [4, 3, 2] {
            assert_eq!(stack.pop(), Some(i));
        }
        stack.extend([5, 6]);
        for i in [6, 5, 1] {
            assert_eq!(stack.pop(), Some(i));
        }
        assert_eq!(stack.pop(), None);
    }
}
