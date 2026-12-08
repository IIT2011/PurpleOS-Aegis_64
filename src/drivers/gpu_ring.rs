#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RingError {
    Invalid,
    Full,
}

/// Stage a complete command sequence in a CPU mapping of a GPU ring. The
/// caller reads the hardware head and publishes the returned tail only after
/// making the writes visible to the GPU.
pub(super) fn stage(
    ring: &mut [u32],
    head: usize,
    tail: usize,
    commands: &[u32],
    alignment: usize,
    nop: u32,
) -> Result<usize, RingError> {
    let size = ring.len();
    if !size.is_power_of_two()
        || !alignment.is_power_of_two()
        || alignment >= size
        || tail >= size
        || head >= size
        || tail % alignment != 0
        || commands.is_empty()
        || commands.len() >= size
    {
        return Err(RingError::Invalid);
    }

    let aligned_len = (commands.len() + alignment - 1) & !(alignment - 1);
    let wrap_padding = if aligned_len > size - tail { size - tail } else { 0 };
    // Keep one DWORD unused so equal pointers consistently mean empty.
    let free = head.wrapping_sub(tail).wrapping_sub(1) & (size - 1);
    if wrap_padding + aligned_len > free {
        return Err(RingError::Full);
    }

    let start = if wrap_padding == 0 {
        tail
    } else {
        ring[tail..].fill(nop);
        0
    };
    ring[start..start + commands.len()].copy_from_slice(commands);
    ring[start + commands.len()..start + aligned_len].fill(nop);
    Ok((start + aligned_len) & (size - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_tail_and_keeps_a_slot_free() {
        let mut ring = [99; 8];
        assert_eq!(stage(&mut ring, 0, 0, &[1, 2, 3], 2, 0), Ok(4));
        assert_eq!(&ring[..4], &[1, 2, 3, 0]);
        assert_eq!(stage(&mut ring, 0, 4, &[4, 5, 6], 2, 0), Err(RingError::Full));
        assert_eq!(&ring[4..], &[99; 4]);
    }

    #[test]
    fn wraps_whole_packets_and_preserves_unread_commands() {
        let mut ring = [99; 16];
        assert_eq!(stage(&mut ring, 8, 14, &[1, 2, 3], 2, 0), Ok(4));
        assert_eq!(&ring[..4], &[1, 2, 3, 0]);
        assert_eq!(&ring[4..14], &[99; 10]);
        assert_eq!(&ring[14..], &[0; 2]);
    }

    #[test]
    fn rejects_invalid_hardware_head_without_writing() {
        let mut ring = [99; 16];
        assert_eq!(stage(&mut ring, 16, 0, &[1], 2, 0), Err(RingError::Invalid));
        assert_eq!(ring, [99; 16]);
    }

    #[test]
    fn accepts_another_fetch_block_after_the_hardware_advances() {
        let mut ring = [99; 1024];
        let commands = [1, 2, 3];
        let nop = 0xffff_1000;
        assert_eq!(stage(&mut ring, 0, 768, &commands, 256, nop), Err(RingError::Full));
        assert_eq!(&ring[768..], &[99; 256]);
        assert_eq!(stage(&mut ring, 256, 768, &commands, 256, nop), Ok(0));
        assert_eq!(&ring[768..771], &commands);
        assert!(ring[771..].iter().all(|&word| word == nop));
    }
}
