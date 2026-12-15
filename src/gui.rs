//! Window (GUI) mode, built with iced 0.12.

use crate::job;
use crate::output::OutputFormat;
use iced::futures::StreamExt;
use iced::futures::channel::mpsc::{UnboundedReceiver, unbounded};
use iced::keyboard::{self, key::Named};
use iced::widget::{Button, Column, Container, PickList, Row, Text, TextInput, text_input};
use iced::{
    Alignment, Application, Command, Element, Event, Settings, Subscription, Theme, event,
    executor, subscription,
};
use std::sync::{Arc, Mutex};
use std::thread;

/// Messages sent from the worker thread to the window.
#[derive(Clone, Debug)]
pub enum Update {
    Log(String),
    Finished(Result<(), String>),
}

#[derive(Clone, Debug, PartialEq)]
enum FocusedField {
    Email,
    Password,
    None,
}

struct ScraperGui {
    email_input: String,
    password_input: String,
    format: OutputFormat,
    status_log: String,
    is_working: bool,
    /// Incremented per run so each run gets its own subscription.
    run_id: u64,
    /// Holds the worker's receiver until the subscription picks it up.
    feed: Arc<Mutex<Option<UnboundedReceiver<Update>>>>,
    focused_field: FocusedField,
    output_path: String,
}

#[derive(Clone, Debug)]
enum Message {
    EmailChanged(String),
    PasswordChanged(String),
    FormatChanged(OutputFormat),
    StartScraping,
    Update(Update),
    TabPressed,
    ChooseOutputPath,
    OutputPathChosen(Option<String>),
    OutputPathChanged(String),
}

/// State of the subscription that relays worker messages into the window.
enum Feed {
    /// Not started yet: still needs to take the receiver.
    Init(Arc<Mutex<Option<UnboundedReceiver<Update>>>>),
    Live(UnboundedReceiver<Update>),
    Closed,
}

/// Waits (without blocking the UI) for the next worker message.
async fn pump(state: Feed) -> (Message, Feed) {
    let mut rx = match state {
        Feed::Init(slot) => {
            let taken = slot.lock().unwrap().take();
            match taken {
                Some(rx) => rx,
                None => return (stopped(), Feed::Closed),
            }
        }
        Feed::Live(rx) => rx,
        Feed::Closed => iced::futures::future::pending().await,
    };
    match rx.next().await {
        Some(update) => (Message::Update(update), Feed::Live(rx)),
        None => (stopped(), Feed::Closed),
    }
}

fn stopped() -> Message {
    Message::Update(Update::Finished(Err(
        "The worker stopped unexpectedly.".to_string()
    )))
}

impl ScraperGui {
    fn blank(format: OutputFormat, output_path: String) -> Self {
        Self {
            email_input: String::new(),
            password_input: String::new(),
            format,
            status_log: String::from("Ready to start..."),
            is_working: false,
            run_id: 0,
            feed: Arc::new(Mutex::new(None)),
            focused_field: FocusedField::None,
            output_path,
        }
    }
}

impl Application for ScraperGui {
    type Executor = executor::Default;
    type Flags = (Option<OutputFormat>, Option<String>);
    type Message = Message;
    type Theme = Theme;

    fn new(flags: Self::Flags) -> (Self, Command<Self::Message>) {
        let format = flags.0.unwrap_or(OutputFormat::Csv);
        let path = flags.1.unwrap_or_default();
        (Self::blank(format, path), Command::none())
    }

    fn title(&self) -> String {
        String::from("Paizo Session Scraper")
    }

    fn update(&mut self, message: Self::Message) -> Command<Self::Message> {
        match message {
            Message::EmailChanged(s) => self.email_input = s,
            Message::PasswordChanged(s) => self.password_input = s,
            Message::FormatChanged(f) => self.format = f,
            Message::StartScraping => {
                if self.is_working {
                    return Command::none();
                }
                if self.email_input.is_empty() || self.password_input.is_empty() {
                    self.status_log = "Error: Please enter email and password.".to_string();
                    return Command::none();
                }
                if self.output_path.is_empty() {
                    self.status_log = "Error: Please choose an output file path.".to_string();
                    return Command::none();
                }

                let (tx, rx) = unbounded();
                *self.feed.lock().unwrap() = Some(rx);
                self.run_id += 1;
                self.status_log = "Starting...\n".to_string();
                self.is_working = true;

                let email = self.email_input.clone();
                let pass = self.password_input.clone();
                let fmt = self.format;
                let path = self.output_path.clone();

                thread::spawn(move || {
                    let log_tx = tx.clone();
                    let result = job::execute(&email, &pass, fmt, &path, &mut |msg| {
                        let _ = log_tx.unbounded_send(Update::Log(msg));
                    });
                    let _ = tx.unbounded_send(Update::Finished(result.map_err(|e| e.to_string())));
                });
            }

            Message::Update(Update::Log(s)) => {
                self.status_log.push_str(&s);
                self.status_log.push('\n');
            }
            Message::Update(Update::Finished(result)) => {
                if !self.is_working {
                    return Command::none(); // stale message from an earlier run
                }
                self.is_working = false;
                match result {
                    Ok(()) => self.status_log.push_str("Done!\n"),
                    Err(e) => {
                        self.status_log.push_str(&format!("Error: {}\n", e));
                    }
                }
            }

            Message::TabPressed => {
                self.focused_field = match self.focused_field {
                    FocusedField::Email => FocusedField::Password,
                    _ => FocusedField::Email,
                };
                return match self.focused_field {
                    FocusedField::Password => text_input::focus(text_input::Id::new("password")),
                    _ => text_input::focus(text_input::Id::new("email")),
                };
            }

            Message::ChooseOutputPath => {
                let extension = self.format.extension();
                return Command::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Output file", &[extension])
                            .set_file_name(format!("sessions.{}", extension))
                            .save_file()
                            .await
                            .map(|f| f.path().to_string_lossy().to_string())
                    },
                    Message::OutputPathChosen,
                );
            }
            Message::OutputPathChosen(path) => {
                if let Some(p) = path {
                    self.output_path = p;
                }
            }
            Message::OutputPathChanged(s) => {
                self.output_path = s;
            }
        }

        Command::none()
    }

    fn view(&self) -> Element<'_, Self::Message> {
        let email_input =
            TextInput::<'_, Message, Theme, iced::Renderer>::new("Email", &self.email_input)
                .id(text_input::Id::new("email"))
                .on_input(Message::EmailChanged)
                .on_submit(Message::TabPressed)
                .padding(10);
        let password_input: TextInput<'_, Message, Theme, iced::Renderer> =
            TextInput::new("Password", &self.password_input)
                .id(text_input::Id::new("password"))
                .on_input(Message::PasswordChanged)
                .padding(10)
                .secure(true);

        let format_picker = PickList::new(
            &OutputFormat::ALL[..],
            Some(&self.format),
            Message::FormatChanged,
        );

        let path_input = TextInput::<'_, Message, Theme, iced::Renderer>::new(
            "Output file path...",
            &self.output_path,
        )
        .on_input(Message::OutputPathChanged)
        .padding(10);

        let browse_btn = Button::new(Text::new("Browse...")).on_press(Message::ChooseOutputPath);

        let path_row = Row::new().push(path_input).push(browse_btn).spacing(10);

        let status_text = Text::new(self.status_log.as_str());

        let start_btn = if self.is_working {
            Button::new(Text::new("Processing..."))
        } else {
            Button::new(Text::new("Start Scraping")).on_press(Message::StartScraping)
        };

        Container::new(
            Column::new()
                .push(Row::new().push(email_input).push(password_input))
                .push(format_picker)
                .push(path_row)
                .push(start_btn)
                .push(status_text)
                .spacing(20)
                .padding(20)
                .align_items(Alignment::Start),
        )
        .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let keys = event::listen_with(|event, _status| {
            if let Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(Named::Tab),
                ..
            }) = event
            {
                Some(Message::TabPressed)
            } else {
                None
            }
        });

        if self.is_working {
            // Listen to the worker only while a run is in progress.
            let progress = subscription::unfold(self.run_id, Feed::Init(self.feed.clone()), pump);
            Subscription::batch([keys, progress])
        } else {
            keys
        }
    }
}

/// Open the window. `format` / `output` pre-fill the form if given.
pub fn run(format: Option<OutputFormat>, output: Option<String>) -> Result<(), String> {
    ScraperGui::run(Settings::with_flags((format, output))).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::executor::block_on;

    fn text_of(m: &Message) -> String {
        match m {
            Message::Update(Update::Log(s)) => format!("log:{}", s),
            Message::Update(Update::Finished(Ok(()))) => "finished-ok".to_string(),
            Message::Update(Update::Finished(Err(e))) => format!("finished-err:{}", e),
            _ => "other".to_string(),
        }
    }

    #[test]
    fn pump_relays_messages_in_order_then_reports_closed() {
        let (tx, rx) = unbounded();
        let slot = Arc::new(Mutex::new(Some(rx)));
        tx.unbounded_send(Update::Log("one".into())).unwrap();
        tx.unbounded_send(Update::Log("two".into())).unwrap();
        tx.unbounded_send(Update::Finished(Ok(()))).unwrap();
        drop(tx); // worker thread gone

        let (m1, s) = block_on(pump(Feed::Init(slot)));
        let (m2, s) = block_on(pump(s));
        let (m3, s) = block_on(pump(s));
        let (m4, _) = block_on(pump(s));
        assert_eq!(text_of(&m1), "log:one");
        assert_eq!(text_of(&m2), "log:two");
        assert_eq!(text_of(&m3), "finished-ok");
        assert!(
            text_of(&m4).starts_with("finished-err:"),
            "closed channel must surface as an error"
        );
    }

    #[test]
    fn pump_without_receiver_reports_stopped() {
        let slot = Arc::new(Mutex::new(None));
        let (m, _) = block_on(pump(Feed::Init(slot)));
        assert!(text_of(&m).starts_with("finished-err:"));
    }
}
