//! Exercise one complete gesture at a time without installing a hook, opening a
//! microphone, activating an application or touching the system clipboard.

use super::tests::{harness, press};
use super::{Cmd, Trigger, KBDLLHOOKSTRUCT, VK_RCONTROL, VK_RSHIFT, WM_KEYDOWN, WM_KEYUP};
use crate::model_fetch::Precision;
use crate::settings::Settings;
use crate::stt::{self, SttEngine};
use crate::windows_factory_ci_fixture::{require_runner, HiddenEdit};
use keebye_core::admission::Admission;
use keebye_core::gesture::{self, Gesture};
use keebye_core::metrics::DictationMetrics;
use keebye_core::session::{
    CapturedAudio, Dispatcher, Injector, PillState, PipelineContext, Policy, Recorder,
    RuleBasedPolisher, Session, Stt, Ui,
};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use windows::core::HSTRING;
use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;

struct Clip(Vec<i16>);
impl Recorder for Clip {
    fn start(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    fn stop_and_take(&mut self) -> CapturedAudio {
        CapturedAudio {
            open_ms: self.0.len() as u64 / 16,
            samples: std::mem::take(&mut self.0),
            complete: true,
            start: keebye_core::session::Start::Whole,
            history_enabled_at_start: false,
            chorded: false,
        }
    }
}

struct Speech<'a>(&'a mut dyn SttEngine);
impl Stt for Speech<'_> {
    fn transcribe(&mut self, samples: &[i16]) -> anyhow::Result<String> {
        self.0.transcribe(samples)
    }
}

struct Plain;
impl Policy for Plain {
    fn context(&mut self) -> PipelineContext {
        PipelineContext {
            enhancement_enabled: false,
            dictionary: vec![],
            voice_snippets: vec![],
            terminal: None,
            command_target: Some(keebye_core::devtext::Target::Agent),
            names: vec![],
            languages: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Plain,
    LateShift,
    Draft,
    FocusMoved,
    ClipboardReplaced,
}

#[derive(Default)]
struct Delivery {
    ordinary: Vec<String>,
    drafts: Vec<String>,
    errors: Vec<String>,
    notices: Vec<String>,
}

#[derive(Clone)]
struct Receiver {
    case: Case,
    edit: Rc<HiddenEdit>,
    log: Rc<RefCell<Delivery>>,
}

impl Injector for Receiver {
    fn inject(&mut self, text: &str, _: Option<DictationMetrics>, history: bool) {
        assert!(!history);
        self.log.borrow_mut().ordinary.push(text.into());
    }

    fn press(&mut self, _: keebye_core::voice_command::VoiceCommand, _: bool) {
        panic!("a draft or dictation must not send a command key");
    }
}

impl Ui for Receiver {
    fn set_state(&mut self, _: PillState) {}
    fn error(&mut self, msg: &str) {
        self.log.borrow_mut().errors.push(msg.into());
    }
    fn notice(&mut self, msg: &str) {
        self.log.borrow_mut().notices.push(msg.into());
    }
}

impl Dispatcher for Receiver {
    fn dispatch(&mut self, text: &str, history: bool) -> Result<String, String> {
        assert!(!history);
        self.log.borrow_mut().drafts.push(text.into());
        // Model the change during the *last* focus check, after staging.
        // Native clipboard behavior is covered in pasteboard/windows_factory_ci.rs.
        let staged = Cell::new(None);
        crate::assistant::handoff(
            "Fixture",
            || Ok(()),
            || true,
            || {
                if staged.get().is_some() {
                    match self.case {
                        Case::FocusMoved => return false,
                        Case::ClipboardReplaced => staged.set(Some("another item")),
                        _ => {}
                    }
                }
                true
            },
            |ready| {
                let (pasted, session) = crate::injector::guarded_paste(
                    ready,
                    || {
                        staged.set(Some(text));
                        Some(text)
                    },
                    |written| staged.get() == Some(*written),
                    || {
                        assert!(self.edit.text().is_empty(), "duplicate delivery");
                        let value = HSTRING::from(staged.get().unwrap());
                        // SAFETY: this test owns the hidden EDIT on this thread.
                        // Only the final write is substituted for a global Ctrl+V.
                        unsafe { SetWindowTextW(self.edit.hwnd, &value) }.is_ok()
                    },
                );
                assert_eq!(session, Some(text));
                pasted
                    .then_some(())
                    .ok_or(crate::injector::Unpasted::Interrupted)
            },
        )
    }
}

fn exercise(engine: &mut dyn SttEngine, case: Case) -> anyhow::Result<()> {
    let directed = !matches!(case, Case::Plain | Case::LateShift);
    let settings = Settings {
        hotkey: "Fn".into(),
        factory_modifier: "RightShift".into(),
        factory_target: true,
        ..Default::default()
    };
    let (mut hook, rx) = harness(settings.hotkey_enum());
    assert_eq!(hook.target_vk, u32::from(VK_RCONTROL.0));
    hook.trigger = Box::new(|| Trigger::Hold);
    let shift = KBDLLHOOKSTRUCT {
        vkCode: u32::from(VK_RSHIFT.0),
        ..Default::default()
    };
    let down: &[u16] = if directed { &[VK_RSHIFT.0] } else { &[] };
    if directed {
        assert!(!hook.process_key(WM_KEYDOWN, &shift, |_| false));
    }
    assert!(press(&mut hook, WM_KEYDOWN, down));
    if case == Case::LateShift {
        assert!(!hook.process_key(WM_KEYDOWN, &shift, |_| false));
    }
    // A repeat cannot change the destination, nor can releasing Shift first.
    let repeat: &[u16] = if case == Case::Plain {
        &[]
    } else {
        &[VK_RSHIFT.0]
    };
    assert!(press(&mut hook, WM_KEYDOWN, repeat));
    if case != Case::Plain {
        assert!(!hook.process_key(WM_KEYUP, &shift, |_| false));
    }
    // A quick release toggles recording. Advance only this hook's clock
    // through the hold threshold without sleeping or depending on scheduling.
    hook.anchor -= keebye_core::hotkey::HOLD_THRESHOLD;
    assert!(press(&mut hook, WM_KEYUP, &[]));

    let file = if directed {
        "fleurs-ro-satellite.wav"
    } else {
        "harvard_16k.wav"
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(file);
    let mut wav = hound::WavReader::open(path)?;
    assert_eq!((wav.spec().channels, wav.spec().sample_rate), (1, 16_000));
    let pcm = wav.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
    let pcm = if directed {
        keebye_core::gain::normalize(&pcm)
    } else {
        pcm
    };
    let receiver = Receiver {
        case,
        edit: Rc::new(HiddenEdit::new(0)?),
        log: Rc::default(),
    };
    let mut session = Session::new(
        Clip(pcm),
        Speech(engine),
        receiver.clone(),
        receiver.clone(),
        Plain,
        RuleBasedPolisher,
    )
    .with_dispatcher(receiver.clone());
    let admission = Admission::default();
    admission.release();
    for expected in [Cmd::StartRecording, Cmd::StopAndInsert] {
        let (cmd, held) = rx.try_recv()?;
        assert_eq!(cmd, expected);
        assert!(admission.admit(cmd));
        // The worker receives a selected destination only at key-down.
        let gesture = if cmd == Cmd::StartRecording {
            gesture::select(held, settings.factory_modifier_enum())
        } else {
            Gesture::Dictate
        };
        assert!(session.handle_admitted_for(cmd, gesture, &admission));
    }
    assert!(rx.try_recv().is_err() && admission.cycle_idle());
    let log = receiver.log.borrow();
    let refused = matches!(case, Case::FocusMoved | Case::ClipboardReplaced);
    assert_eq!(log.errors.len(), usize::from(refused), "{:?}", log.errors);
    assert_eq!(log.drafts.len(), usize::from(directed));
    assert_eq!(log.ordinary.len(), usize::from(!directed));
    if directed {
        let lower = log.drafts[0].to_lowercase();
        assert!(
            lower.contains("satelit") && lower.contains("apel"),
            "{lower}"
        );
        assert!(
            lower.contains("spațiu") || lower.contains("primește"),
            "{lower}"
        );
    } else {
        let lower = log.ordinary[0].to_lowercase();
        assert!(lower.contains("fox") && lower.contains("dog"), "{lower}");
    }
    if case == Case::Draft {
        assert_eq!(receiver.edit.text(), log.drafts[0]);
        assert_eq!(log.notices, ["Review in Fixture before sending"]);
    } else {
        assert!(receiver.edit.text().is_empty() && log.notices.is_empty());
    }
    Ok(())
}

#[test]
#[ignore = "requires local Parakeet weights on an opted-in Windows runner"]
fn shortcut_routes_local_speech_to_a_reviewed_draft() -> anyhow::Result<()> {
    require_runner()?;
    let path = std::env::var("KEEBYE_MODEL_DIR")?;
    let mut engine = stt::default_engine(Path::new(&path), Precision::Int8)?;
    for case in [
        Case::Plain,
        Case::Draft,
        Case::LateShift,
        Case::FocusMoved,
        Case::ClipboardReplaced,
    ] {
        eprintln!("Windows speech route {case:?}");
        exercise(engine.as_mut(), case)?;
    }
    Ok(())
}
