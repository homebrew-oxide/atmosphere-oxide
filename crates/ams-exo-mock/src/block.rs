// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

use ams_reg::{Register, RegisterValue, Registers};
use ams_util::Timer;

/// Something that a driver did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Write(&'static str, usize, u32),
    Wait(u32),
    /// A mark from the test or from another mock.
    Mark(&'static str),
}

type Log = Rc<RefCell<Vec<Event>>>;

/// The log that all mocks of a test write to.
#[derive(Clone, Default)]
pub struct Bus {
    log: Log,
    time: Rc<Cell<u32>>,
    shared: Rc<RefCell<HashMap<&'static str, Rc<State>>>>,
}

impl Bus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a block with only zeros in it.
    pub fn block<B: ams_reg::Block>(&self, name: &'static str) -> Block<B> {
        Block {
            state: Rc::new(self.state(name, B::SIZE)),
            marker: PhantomData,
        }
    }

    /// Returns the block that belongs to a name. It is new in the first call.
    pub fn shared_block<B: ams_reg::Block>(&self, name: &'static str) -> Block<B> {
        let mut shared = self.shared.borrow_mut();
        let state = shared
            .entry(name)
            .or_insert_with(|| Rc::new(self.state(name, B::SIZE)));
        assert_eq!(state.memory.borrow().len(), B::SIZE, "wrong type of block");
        Block {
            state: state.clone(),
            marker: PhantomData,
        }
    }

    fn state(&self, name: &'static str, size: usize) -> State {
        State {
            name,
            log: self.log.clone(),
            memory: RefCell::new(vec![0; size]),
            scripts: RefCell::default(),
            hooks: RefCell::default(),
        }
    }

    /// Creates a clock that moves on by a microsecond for each look at it.
    pub fn timer(&self) -> Clock {
        Clock(self.clone())
    }

    pub fn mark(&self, name: &'static str) {
        self.log.borrow_mut().push(Event::Mark(name));
    }

    /// Takes everything out of the log.
    pub fn take(&self) -> Vec<Event> {
        self.log.take()
    }

    /// Empties the log and returns the writes that were in it.
    pub fn take_writes(&self) -> Vec<(&'static str, usize, u32)> {
        let writes = self.take().into_iter().filter_map(|event| match event {
            Event::Write(name, offset, value) => Some((name, offset, value)),
            _ => None,
        });
        writes.collect()
    }
}

impl fmt::Debug for Bus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bus")
            .field("log", &self.log)
            .field("time", &self.time)
            .finish_non_exhaustive()
    }
}

type Hook = Rc<dyn Fn(u32) -> u32>;

struct State {
    name: &'static str,
    log: Log,
    memory: RefCell<Vec<u8>>,
    scripts: RefCell<HashMap<usize, VecDeque<u32>>>,
    hooks: RefCell<HashMap<usize, Hook>>,
}

/// A register block. Clones share the registers.
pub struct Block<B> {
    state: Rc<State>,
    marker: PhantomData<fn() -> B>,
}

impl<B> Clone for Block<B> {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
            marker: PhantomData,
        }
    }
}

impl<B: ams_reg::Block> Block<B> {
    /// Changes a register without a trace in the log.
    pub fn preset<T: RegisterValue>(&self, register: Register<B, T>, value: u32) {
        self.store(register.offset(), size_of::<T>(), value);
    }

    /// Returns what is in a register.
    pub fn peek<T: RegisterValue>(&self, register: Register<B, T>) -> u32 {
        self.load(register.offset(), size_of::<T>())
    }

    /// Makes the next reads of a register return `values`, before it shows its
    /// real content again.
    pub fn script(&self, register: Register<B>, values: impl IntoIterator<Item = u32>) {
        let mut scripts = self.state.scripts.borrow_mut();
        scripts.entry(register.offset()).or_default().extend(values);
    }

    /// Calls `hook` for each write to a register and keeps what it returns.
    pub fn on_write(&self, register: Register<B>, hook: impl Fn(u32) -> u32 + 'static) {
        let mut hooks = self.state.hooks.borrow_mut();
        hooks.insert(register.offset(), Rc::new(hook));
    }

    fn load(&self, offset: usize, size: usize) -> u32 {
        let memory = self.state.memory.borrow();
        let bytes = memory[offset..offset + size].iter().rev();
        bytes.fold(0, |value, byte| value << 8 | u32::from(*byte))
    }

    fn store(&self, offset: usize, size: usize, value: u32) {
        assert!(size <= size_of::<u32>(), "the mock has no wider registers");
        let mut memory = self.state.memory.borrow_mut();
        memory[offset..offset + size].copy_from_slice(&value.to_le_bytes()[..size]);
    }
}

impl<B: ams_reg::Block> Registers<B> for Block<B> {
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        let mut scripts = self.state.scripts.borrow_mut();
        let scripted = scripts.get_mut(&register.offset());
        let value = scripted.and_then(VecDeque::pop_front);
        T::from_u32(value.unwrap_or_else(|| self.peek(register)))
    }

    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        let (offset, value) = (register.offset(), value.low_u32());
        let event = Event::Write(self.state.name, offset, value);
        self.state.log.borrow_mut().push(event);
        let hook = self.state.hooks.borrow().get(&offset).cloned();
        self.store(
            offset,
            size_of::<T>(),
            hook.map_or(value, |hook| hook(value)),
        );
    }
}

impl<B> fmt::Debug for Block<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Block({})", self.state.name)
    }
}

/// The clock of a [`Bus`]. Waits show up in the log and take no real time.
#[derive(Clone, Debug)]
pub struct Clock(Bus);

impl Timer for Clock {
    fn now_us(&self) -> u32 {
        let time = &self.0.time;
        time.replace(time.get().wrapping_add(1))
    }

    fn wait_us(&self, us: u32) {
        self.0.time.set(self.0.time.get().wrapping_add(us));
        self.0.log.borrow_mut().push(Event::Wait(us));
    }
}
