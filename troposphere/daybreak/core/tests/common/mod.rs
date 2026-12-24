// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! A console that does what a test tells it, with a server for `ams:su`, and the app on it.

// Every test uses another part.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use ams_daybreak::{Daybreak, FONT, SCREEN_HEIGHT, SCREEN_WIDTH, System, UpdateService};
use nanovg::{Context, Flags, Frame, ImageUpdate, Picture, Shape, Uniforms, Vertex, VerticalAlign};
use nx_mock::{Answer, Mock, Request};
use nx_services::hid::NpadButton;
use nx_services::{Client, SystemVersion};
use nx_sf::result::KernelError;
use nx_sf::{ResultCode, Service};

/// The session of the operation that prepares an update.
const PREPARATION: u32 = 0x500;

/// What the console answers.
#[derive(Debug)]
pub struct State {
    /// The configuration items of the secure monitor.
    pub config: BTreeMap<u32, Result<u64, u32>>,
    pub folders: BTreeMap<String, Vec<String>>,
    pub is_nso: bool,
    pub is_ex_fat_supported: bool,
    /// The output of the first two commands of `ams:su`.
    pub information: Vec<u8>,
    pub validation: Vec<u8>,
    /// The result code of a wait for the end of the preparation.
    pub wait: u32,
    pub is_prepared: bool,
    /// The current and the total size.
    pub progress: [i64; 2],
    /// Result codes by the name of the call. The others succeed.
    pub errors: BTreeMap<String, u32>,
    /// What the app asked for.
    pub calls: Vec<String>,
    is_preparing: bool,
}

impl State {
    fn call(&mut self, name: &str, call: String) -> Result<(), ResultCode> {
        self.calls.push(call);
        self.result(name)
    }

    fn result(&self, name: &str) -> Result<(), ResultCode> {
        match self.errors.get(name) {
            Some(&code) => Err(ResultCode::from_raw(code)),
            None => Ok(()),
        }
    }

    /// Answers a request about the preparation. The app does not ask again after an error.
    fn preparation(&mut self, name: &str) -> Result<(), ResultCode> {
        let result = self.result(name);
        self.is_preparing &= result.is_ok();
        result
    }

    /// Answers a request to `ams:su`.
    fn answer(&mut self, request: &Request) -> Result<Answer, ResultCode> {
        let answer = Answer::new();
        if request.session.0 == PREPARATION {
            match request.command() {
                0 => self.preparation("get")?,
                1 => self.calls.push("cancel".into()),
                other => panic!("unknown command {other} of the operation"),
            }
            return Ok(answer);
        }
        let path = || {
            let bytes = &request.inputs[0];
            assert_eq!(bytes.len(), 0x301);
            let len = bytes.iter().position(|&byte| byte == 0).unwrap();
            String::from_utf8(bytes[..len].to_vec()).unwrap()
        };
        Ok(match request.command() {
            0 => {
                self.call("information", format!("information {}", path()))?;
                answer.data(&self.information)
            }
            1 => {
                self.call("validate", format!("validate {}", path()))?;
                answer.data(&self.validation)
            }
            2 => {
                let data = request.data();
                let size = u64::from_le_bytes(data[8..16].try_into().unwrap());
                let call = format!("setup {size:x} {} {}", path(), data[0]);
                self.call("setup", call)?;
                answer
            }
            4 => {
                self.call("prepare", "prepare".into())?;
                self.is_preparing = true;
                answer.object(PREPARATION).copy_handle(0x600)
            }
            5 => {
                self.preparation("progress")?;
                answer.data(&self.progress.map(i64::to_le_bytes).concat())
            }
            6 => {
                self.preparation("prepared")?;
                self.is_preparing &= !self.is_prepared;
                answer.data(&[self.is_prepared.into()])
            }
            7 => {
                self.call("apply", "apply".into())?;
                answer
            }
            other => panic!("unknown command {other}"),
        })
    }
}

/// A console with an update on its SD card that can be installed.
#[derive(Clone)]
pub struct Console {
    pub mock: Mock,
    pub state: Rc<RefCell<State>>,
}

impl Console {
    pub fn new() -> Self {
        let state = State {
            config: BTreeMap::from([
                // The version 1.8.0, in the upper bytes.
                (65000, Ok(0x0108 << 48)),
                (65004, Ok(0)),
                (65007, Ok(0)),
                (65011, Ok(0x1300_0000)),
                (5, Ok(0)),
            ]),
            folders: [("/", ["switch", "update"].as_slice()), ("/switch/", &["a"])]
                .map(|(path, names)| (path.into(), names.iter().map(|&name| name.into()).collect()))
                .into(),
            is_nso: false,
            is_ex_fat_supported: false,
            information: information(system_version(18, 1, 0), true, 2),
            validation: validation(0, 0, 0),
            wait: KernelError::TimedOut.code().raw(),
            is_prepared: false,
            progress: [0; 2],
            errors: BTreeMap::new(),
            calls: vec![],
            is_preparing: false,
        };
        let console = Self {
            mock: Mock::new(),
            state: Rc::new(RefCell::new(state)),
        };
        let state = console.state.clone();
        console.mock.serve(move |request, _| {
            let answer = state.borrow_mut().answer(request);
            Some(answer.unwrap_or_else(Answer::error))
        });
        console
    }

    pub fn fail(&self, name: &str, code: u32) {
        self.state.borrow_mut().errors.insert(name.into(), code);
    }

    /// Takes the calls since the last time.
    pub fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.state.borrow_mut().calls)
    }

    /// Lets the wait of the next update return what the state says.
    pub fn prepare_wait(&self) {
        let mut state = self.state.borrow_mut();
        if state.is_preparing && state.wait != 0 {
            let code = ResultCode::from_raw(state.wait);
            self.mock.finish_wait(Err(code));
            state.is_preparing = code == KernelError::TimedOut.code();
        }
    }
}

impl System for Console {
    type Kernel = Mock;

    fn config(&self, item: u32) -> Result<u64, ResultCode> {
        self.state.borrow().config[&item].map_err(ResultCode::from_raw)
    }

    fn is_nso(&self) -> bool {
        self.state.borrow().is_nso
    }

    fn update_service(&self) -> Result<UpdateService<Mock>, ResultCode> {
        self.state.borrow().result("connect")?;
        // SAFETY: the mock does not access addresses in the data of a request.
        let service = unsafe { Service::new(self.mock.session()) };
        let version = SystemVersion::new(18, 0, 0);
        Ok(UpdateService::new(Client::new(service, version)))
    }

    fn folders(&self, path: &str) -> Result<Vec<String>, ResultCode> {
        let state = self.state.borrow();
        state.result("folders")?;
        Ok(state.folders.get(path).cloned().unwrap_or_default())
    }

    fn is_ex_fat_supported(&self) -> bool {
        self.state.borrow().is_ex_fat_supported
    }

    fn deactivate_home_button(&self) {
        self.state.borrow_mut().calls.push("home".into());
    }

    fn reset_to_factory_settings_for_refurbishment(&self) -> Result<(), ResultCode> {
        let mut state = self.state.borrow_mut();
        state.call("refurbishment", "refurbishment".into())
    }

    fn reset_to_factory_settings(&self) -> Result<(), ResultCode> {
        let mut state = self.state.borrow_mut();
        state.call("factory", "factory".into())
    }

    fn shut_down(&self) {
        self.state.borrow_mut().calls.push("shutdown".into());
    }

    fn reboot(&self) {
        self.state.borrow_mut().calls.push("reboot".into());
    }
}

pub fn system_version(major: u32, minor: u32, micro: u32) -> u32 {
    major << 26 | minor << 20 | micro << 16
}

/// The output of the first command of `ams:su`.
pub fn information(version: u32, has_ex_fat: bool, variations: u32) -> Vec<u8> {
    let mut bytes = vec![0; 0x4C];
    bytes[..4].copy_from_slice(&version.to_le_bytes());
    bytes[4] = has_ex_fat.into();
    bytes[8..12].copy_from_slice(&variations.to_le_bytes());
    bytes
}

/// The output of the second command of `ams:su`, with the version of the missing content.
pub fn validation(result: u32, ex_fat_result: u32, version: u32) -> Vec<u8> {
    let mut bytes = [result, ex_fat_result].map(u32::to_le_bytes).concat();
    bytes.extend(0x0100_0000_0000_0819u64.to_le_bytes());
    bytes.extend(version.to_le_bytes());
    bytes.extend([1, 0, 0, 0]);
    bytes.extend(0xA0..0xB0);
    bytes
}

pub const SIZE: [f32; 2] = [SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32];

static FONT_FILE: LazyLock<Vec<u8>> = LazyLock::new(stb_truetype::test_font);

pub fn canvas() -> Context<'static> {
    let mut context = Context::new(Flags::ANTIALIAS | Flags::STENCIL_STROKES);
    context.create_font_mem(FONT, &FONT_FILE[..]).unwrap();
    context
}

/// The app with its last frame.
pub struct App {
    pub console: Console,
    app: Daybreak<Console>,
    canvas: Context<'static>,
    pub frame: Frame,
    images: Vec<ImageUpdate>,
}

impl App {
    /// Opens the first menu and shows it.
    pub fn start(console: &Console) -> Self {
        Self::start_with(console, None)
    }

    pub fn start_with(console: &Console, update_path: Option<&str>) -> Self {
        let mut app = Self {
            console: console.clone(),
            app: Daybreak::new(console.clone(), update_path).unwrap(),
            canvas: canvas(),
            frame: Frame::default(),
            images: vec![],
        };
        app.wait();
        app
    }

    pub fn step(&mut self, pressed: NpadButton, touches: &[[u32; 2]]) -> Result<(), ResultCode> {
        self.console.prepare_wait();
        self.app.update(pressed, touches)?;
        self.canvas.begin_frame(SIZE[0], SIZE[1], 1.0);
        self.app.draw(&mut self.canvas, Duration::from_secs(1));
        self.frame = self.canvas.end_frame().clone();
        self.images.extend(self.frame.images.iter().cloned());
        Ok(())
    }

    /// Runs a frame without input.
    pub fn wait(&mut self) {
        self.step(NpadButton::default(), &[]).unwrap();
    }

    /// Runs a frame in which a button goes down.
    pub fn press(&mut self, button: NpadButton) {
        self.step(button, &[]).unwrap();
    }

    /// Runs a frame in which fingers are on the screen.
    pub fn touch(&mut self, touches: &[[u32; 2]]) {
        self.step(NpadButton::default(), touches).unwrap();
    }

    /// Touches the screen, and lets go in the next frame.
    pub fn tap(&mut self, x: u32, y: u32) {
        self.touch(&[[x, y]]);
        self.wait();
    }

    /// Draws the last frame.
    pub fn picture(&self) -> Picture {
        let mut picture = Picture::new(SCREEN_WIDTH as usize, SCREEN_HEIGHT as usize);
        picture.draw(&Frame {
            images: self.images.clone(),
            ..self.frame.clone()
        });
        picture
    }

    pub fn is_exit_requested(&self) -> bool {
        self.app.is_exit_requested()
    }

    /// The colors of all lines with this text.
    fn colors(&self, text: &str) -> Vec<[f32; 4]> {
        let expected = [18.0, 20.0, 24.0, (47.0 - text.len() as f32 * 0.5).min(32.0)]
            .map(|size| shape(&line(text, size)));
        let calls = self
            .frame
            .calls
            .iter()
            .filter_map(|call| match &call.shape {
                Shape::Triangles { vertices } => {
                    let vertices = vertices.start as usize..vertices.end as usize;
                    let shape = shape(&self.frame.vertices[vertices]);
                    let is_same = |expected: &Vec<[f32; 2]>| {
                        // The start of a line decides how the glyphs in it are rounded.
                        let is_close = |([x, y], [u, v]): (&[f32; 2], &[f32; 2])| {
                            (x - u).abs() <= 1.0 && (y - v).abs() <= 1.0
                        };
                        expected.len() == shape.len() && expected.iter().zip(&shape).all(is_close)
                    };
                    expected
                        .iter()
                        .any(is_same)
                        .then(|| inner_color(&call.uniforms))
                }
                _ => None,
            });
        calls.collect()
    }

    #[track_caller]
    pub fn assert_shows(&self, text: &str) {
        assert!(!self.colors(text).is_empty(), "there is no {text:?}");
    }

    pub fn shows(&self, text: &str) -> bool {
        !self.colors(text).is_empty()
    }

    /// Checks which button is selected.
    #[track_caller]
    pub fn assert_selected(&self, text: &str) {
        assert_eq!(self.colors(text), [[1.0; 4]], "{text:?} is not selected");
    }

    #[track_caller]
    pub fn assert_disabled(&self, text: &str) {
        let expected = [0.0, 0.0, 0.0, 64.0 / 255.0];
        assert_eq!(self.colors(text), [expected], "{text:?} is not disabled");
    }
}

/// Draws one line of text at the upper left corner.
fn line(text: &str, size: f32) -> Vec<Vertex> {
    let mut canvas = canvas();
    canvas.begin_frame(SIZE[0], SIZE[1], 1.0);
    canvas.font_size(size);
    canvas.text_align(VerticalAlign::Top);
    canvas.text(0.0, 0.0, text);
    canvas.end_frame().vertices.clone()
}

/// The vertices relative to the first one.
fn shape(vertices: &[Vertex]) -> Vec<[f32; 2]> {
    vertices
        .iter()
        .map(|vertex| [vertex.x - vertices[0].x, vertex.y - vertices[0].y])
        .collect()
}

fn inner_color(uniforms: &Uniforms) -> [f32; 4] {
    bytemuck::cast_slice(bytemuck::bytes_of(uniforms))[24..28]
        .try_into()
        .unwrap()
}
