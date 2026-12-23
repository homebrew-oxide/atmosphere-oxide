// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_util::align::{align_down, align_up, contains, has_overlap, is_aligned};
use ams_util::intrusive::{List, ListLink};
use ams_util::{
    BitFlagSet, BitSet, BoundedMap, FixedMap, InsertError, TimeSpan, Timer, TinyMt, Uuid, bit_pack,
    format_to, four_cc, impl_linked, reverse_four_cc, scale_up,
};

#[test]
fn aligns() {
    assert_eq!(align_up(0x1001, 0x1000), 0x2000);
    assert_eq!(align_up(0x1000, 0x1000), 0x1000);
    assert_eq!(align_up(usize::MAX, 0x1000), 0);
    assert_eq!(align_down(0x1FFF, 0x1000), 0x1000);
    assert!(is_aligned(0x40, 0x40) && !is_aligned(0x41, 0x40));
    assert!(has_overlap(0, 10, 9, 1) && has_overlap(9, 1, 0, 10));
    assert!(!has_overlap(0, 10, 10, 1));
    assert!(contains(4, 4, 7) && !contains(4, 4, 8));
}

bit_pack! {
    #[derive(PartialEq, Eq)]
    struct Pack(u32) {
        flag / with_flag: 0, 1 => bool;
        small / with_small: 1, 3 => u8;
        high / with_high: 16, 16 => u16;
    }
}

bit_pack! {
    struct Whole(u64) {
        all / with_all: 0, 64 => u64;
    }
}

#[test]
fn packs_bits() {
    let pack = Pack::new()
        .with_flag(true)
        .with_small(0xF)
        .with_high(0xBEEF);
    assert_eq!(pack.bits(), 0xBEEF_000F);
    assert_eq!((pack.flag(), pack.small(), pack.high()), (true, 7, 0xBEEF));
    assert_eq!(pack.with_small(2).with_flag(false).bits(), 0xBEEF_0004);
    assert_eq!(Whole::new().with_all(u64::MAX).all(), u64::MAX);
}

#[test]
fn flag_sets_clear_unused_bits() {
    type Flags = BitFlagSet<70, 2>;
    let mut flags = Flags::EMPTY.with(0).with(69);
    assert_eq!(flags.words(), &[1, 1 << 5]);
    assert_eq!((!flags).count(), 68);
    assert!((flags | !flags).all() && (flags & !flags).none());
    flags.toggle(69);
    assert!(!flags.test(69) && flags.any());
    assert_eq!(BitFlagSet::<4, 1, u32>::from_words([0xFF]).words(), &[0xF]);
}

#[test]
fn bit_sets_scan_across_words() {
    let mut set = BitSet::<3, u8>::new();
    assert_eq!((set.first(), set.next_after(0)), (24, 24));
    for bit in [3, 7, 17] {
        set.insert(bit);
    }
    assert_eq!(set.first(), 3);
    assert_eq!(set.next_after(3), 7);
    assert_eq!(set.next_after(4), 7);
    assert_eq!(set.next_after(7), 17);
    assert_eq!(set.next_after(17), 24);
    assert_eq!(set.next_after(23), 24);
    set.remove(3);
    assert!(!set.contains(3) && set.first() == 7);
}

#[test]
fn bounded_map_keeps_unique_keys() {
    let mut map = BoundedMap::<_, _, 2>::new();
    assert_eq!(map.insert(1, 'a'), Ok(()));
    assert_eq!(map.insert(1, 'b'), Err('b'));
    assert_eq!(map.insert_or_assign(1, 'c'), Ok(()));
    assert_eq!(map.insert(2, 'd'), Ok(()));
    assert!(map.is_full());
    assert_eq!(map.insert_or_assign(3, 'e'), Err('e'));
    map.retain(|&key, _| key != 1);
    assert_eq!((map.get(&1), map.get(&2)), (None, Some(&'d')));
    assert_eq!(map.remove(&2), Some('d'));
    assert_eq!(map.iter().count(), 0);
}

#[test]
fn fixed_map_stays_sorted() {
    let mut map = FixedMap::<_, _, 4>::new();
    for key in [30, 10, 40, 20] {
        assert_eq!(map.insert(key, key * 2), Ok(()));
    }
    assert_eq!(map.insert(10, 0), Err(InsertError::Exists));
    assert_eq!(map.insert(50, 0), Err(InsertError::Full));
    assert!(map.iter().map(|(&key, _)| key).eq([10, 20, 30, 40]));
    assert_eq!(map.remove(&20), Some(40));
    assert_eq!(map.remove(&20), None);
    assert_eq!((map.len(), map.get(&40)), (3, Some(&80)));
    map.clear();
    assert!(map.is_empty() && !map.contains_key(&10));
}

#[test]
fn formats_with_truncation() {
    let mut buffer = [0xFF; 4];
    assert_eq!(format_to(&mut buffer, format_args!("{}", 1234)), 4);
    assert_eq!(&buffer, b"123\0");
    assert_eq!(format_to(&mut buffer, format_args!("{}{}", 'a', 'b')), 2);
    assert_eq!(&buffer[..3], b"ab\0");
    assert_eq!(format_to(&mut [], format_args!("abc")), 3);
}

#[test]
fn four_cc_uses_memory_order() {
    assert_eq!(four_cc(b"AFE2").to_ne_bytes(), *b"AFE2");
    assert_eq!(reverse_four_cc(b"AFE2").to_ne_bytes(), *b"2EFA");
}

#[test]
fn uuid_text_round_trips() {
    let text = "01234567-89ab-cdef-0123-456789abcdef";
    let uuid = Uuid::parse(text.as_bytes()).unwrap();
    assert_eq!(uuid.0[..4], [0x01, 0x23, 0x45, 0x67]);
    assert_eq!(uuid.to_string(), text);
    assert_eq!(Uuid::parse(&text.as_bytes()[1..]), None);
    assert_eq!(Uuid::parse(text.replace('-', "0").as_bytes()), None);
}

#[test]
fn time_spans_convert() {
    assert_eq!(TimeSpan::from_days(1).as_hours(), 24);
    assert_eq!(TimeSpan::from_millis(-1500).as_secs(), -1);
    assert_eq!(
        (TimeSpan::from_secs(2) - TimeSpan::from_millis(1)).as_micros(),
        1_999_000
    );
    assert_eq!(
        TimeSpan::from(core::time::Duration::MAX).as_nanos(),
        i64::MAX
    );
}

#[test]
fn scales_ticks_without_overflow() {
    assert_eq!(scale_up(1, 19_200_000, 1_000_000_000), 1);
    assert_eq!(
        scale_up(1_000_000_000, 19_200_000, 1_000_000_000),
        19_200_000
    );
    let days = TimeSpan::from_days(365 * 100).as_nanos();
    let expected = (i128::from(days) * 19_200_000 + 999_999_999) / 1_000_000_000;
    assert_eq!(
        i128::from(scale_up(days, 19_200_000, 1_000_000_000)),
        expected
    );
}

#[test]
fn tiny_mt_matches_the_reference() {
    // The first outputs of the reference generator with upstream's parameters.
    let mut rng = TinyMt::from_seed(1);
    let first: Vec<u32> = (0..5).map(|_| rng.next_u32()).collect();
    assert_eq!(
        first,
        [
            2_545_341_989,
            981_918_433,
            3_715_302_833,
            2_387_538_352,
            3_591_001_365
        ]
    );

    let copy = &mut TinyMt::from_state(rng.state());
    assert_eq!(copy.next_u64(), rng.next_u64());
    assert!((0.0..1.0).contains(&rng.next_f64()) && (0.0..1.0).contains(&rng.next_f32()));
}

#[test]
fn tiny_mt_fills_unaligned_buffers() {
    #[repr(align(4))]
    struct Buffer([u8; 12]);

    let mut buffer = Buffer([0; 12]);
    TinyMt::from_seed(7).fill(&mut buffer.0[1..11]);
    let mut rng = TinyMt::from_seed(7);
    let words = [0; 3].map(|_: u32| rng.next_u32().to_ne_bytes());
    assert_eq!(buffer.0[1..4], words[0][..3]);
    assert_eq!(buffer.0[4..8], words[1]);
    assert_eq!(buffer.0[8..11], words[2][..3]);
    assert_eq!((buffer.0[0], buffer.0[11]), (0, 0));
}

#[test]
fn timers_wait_across_a_wrap() {
    struct Fake(core::cell::Cell<u32>);
    impl Timer for Fake {
        fn now_us(&self) -> u32 {
            self.0.replace(self.0.get().wrapping_add(3))
        }
    }
    let timer = Fake(core::cell::Cell::new(u32::MAX - 4));
    timer.wait_us(10);
    assert!(timer.0.get() >= 5 && timer.0.get() < 20);
}

struct Ready;
struct Waiting;

struct Task {
    id: u32,
    ready: ListLink<Task>,
    waiting: ListLink<Task>,
}

impl_linked!(ListLinked<Ready> for Task { ready });
impl_linked!(ListLinked<Waiting> for Task { waiting });

fn tasks<const N: usize>() -> [Task; N] {
    std::array::from_fn(|id| Task {
        id: id as u32,
        ready: ListLink::new(),
        waiting: ListLink::new(),
    })
}

fn ids<Tag>(list: &List<'_, Task, Tag>) -> Vec<u32>
where
    Task: ams_util::intrusive::ListLinked<Tag>,
{
    let forward: Vec<_> = list.iter().map(|task| task.id).collect();
    let mut backward: Vec<_> = list.iter().rev().map(|task| task.id).collect();
    backward.reverse();
    assert_eq!(forward, backward);
    forward
}

#[test]
fn lists_link_and_unlink() {
    let tasks = tasks::<5>();
    let mut ready = List::<Task, Ready>::new();
    let mut waiting = List::<Task, Waiting>::new();
    for task in &tasks {
        ready.push_back(task);
        waiting.push_front(task);
    }
    assert_eq!(ids(&ready), [0, 1, 2, 3, 4]);
    assert_eq!(ids(&waiting), [4, 3, 2, 1, 0]);

    // SAFETY: The task is in the list.
    unsafe { ready.remove(&tasks[2]) };
    assert!(!tasks[2].ready.is_linked() && tasks[2].waiting.is_linked());
    ready.retain(|task| task.id != 0);
    assert_eq!(ids(&ready), [1, 3, 4]);
    assert_eq!(ready.pop_back().map(|task| task.id), Some(4));
    assert_eq!((ready.len(), waiting.len()), (2, 5));

    drop(waiting);
    assert!(tasks.iter().all(|task| !task.waiting.is_linked()));
}

#[test]
fn cursors_insert_splice_and_split() {
    let tasks = tasks::<6>();
    let mut list = List::<Task, Ready>::new();
    list.push_back(&tasks[0]);
    list.push_back(&tasks[3]);

    let mut middle = List::new();
    middle.push_back(&tasks[1]);
    middle.push_back(&tasks[2]);

    let mut cursor = list.cursor_front();
    cursor.move_next();
    cursor.splice_before(&mut middle);
    assert!(middle.is_empty());
    assert_eq!(ids(&list), [0, 1, 2, 3]);

    let mut cursor = list.cursor_end();
    cursor.insert_before(&tasks[4]);
    cursor.move_prev();
    cursor.move_prev();
    let mut head = cursor.split_before();
    assert_eq!((ids(&head), ids(&list)), (vec![0, 1, 2], vec![3, 4]));
    assert!(list.cursor_front().split_before().is_empty());

    list.append(&mut head);
    assert_eq!(ids(&list), [3, 4, 0, 1, 2]);
    assert!(list.cursor_end().split_before().len() == 5 && list.is_empty());
}

#[test]
#[should_panic = "already in a list"]
fn lists_refuse_a_linked_item() {
    let tasks = tasks::<1>();
    let mut first = List::<Task, Ready>::new();
    let mut second = List::<Task, Ready>::new();
    first.push_back(&tasks[0]);
    second.push_back(&tasks[0]);
}
