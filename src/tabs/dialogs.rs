use std::{cell::OnceCell, collections::VecDeque, path::PathBuf, sync::Arc};

use gpui::{Context, EventEmitter, Task};

use crate::scripting::{Dialog, DialogId, DialogRequest, ToDialogs};

#[derive(PartialEq, Eq)]
pub(crate) struct ActiveDialog {
    pub(crate) reply_id: DialogId,
    pub(crate) script: PathBuf,
    pub(crate) request: DialogRequest,
}

pub(crate) enum DialogReply {
    Accept { text: Option<String> },
    Cancel,
    Pick(usize),
}

#[derive(Default)]
pub(crate) struct DialogQueue {
    script: PathBuf,
    queue: VecDeque<Dialog>,
    active: OnceCell<Arc<ActiveDialog>>,
    listening: Option<Task<()>>,
}

pub(crate) struct DialogQueueChanged;

impl EventEmitter<DialogQueueChanged> for DialogQueue {}

impl DialogQueue {
    pub(crate) fn active(&self) -> Option<Arc<ActiveDialog>> {
        let front = self.queue.front()?;
        Some(
            self.active
                .get_or_init(|| {
                    Arc::new(ActiveDialog {
                        reply_id: front.reply_id,
                        script: self.script.clone(),
                        request: front.request.clone(),
                    })
                })
                .clone(),
        )
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.active.take();
        cx.emit(DialogQueueChanged);
    }

    pub(crate) fn waiting(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(crate) fn start(
        &mut self,
        script: PathBuf,
        messages: async_channel::Receiver<ToDialogs>,
        cx: &mut Context<Self>,
    ) {
        self.end(cx);
        self.script = script;
        self.listening = Some(cx.spawn(async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                if this
                    .update(cx, |this, cx| {
                        let before = this.queue.front().map(|dialog| dialog.reply_id);
                        match message {
                            ToDialogs::Open(dialog) => this.queue.push_back(dialog),
                            ToDialogs::Close(id) => this.queue.retain(|dialog| dialog.id != id),
                        }
                        if before != this.queue.front().map(|dialog| dialog.reply_id) {
                            this.changed(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn end(&mut self, cx: &mut Context<Self>) {
        self.listening = None;
        if self.waiting() {
            self.queue.clear();
            self.changed(cx);
        }
    }

    pub(crate) fn reply(
        &mut self,
        reply_id: DialogId,
        reply: DialogReply,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(front) = self
            .queue
            .front()
            .filter(|dialog| dialog.reply_id == reply_id)
        else {
            return false;
        };
        match (&front.request, &reply) {
            (DialogRequest::Choose { choices, .. }, DialogReply::Pick(index))
                if *index < choices.len() => {}
            (DialogRequest::Prompt { .. }, DialogReply::Accept { text: Some(_) })
            | (
                DialogRequest::Alert { .. } | DialogRequest::Confirm { .. },
                DialogReply::Accept { text: None },
            )
            | (
                DialogRequest::Choose { .. }
                | DialogRequest::Prompt { .. }
                | DialogRequest::Confirm { .. },
                DialogReply::Cancel,
            ) => {}
            _ => return false,
        }
        let dialog = self.queue.pop_front().unwrap();
        match reply {
            DialogReply::Accept { text } => dialog.accept(text.as_deref().unwrap_or_default()),
            DialogReply::Cancel => dialog.cancel(),
            DialogReply::Pick(index) => dialog.pick(index),
        }
        self.changed(cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    #[gpui::test]
    fn a_late_reply_cannot_answer_the_same_script_call_in_a_new_run(cx: &mut gpui::TestAppContext) {
        let queue = cx.new(|_| DialogQueue::default());
        let open = |cx: &mut gpui::TestAppContext| {
            let (send, messages) = async_channel::unbounded();
            let (dialog, _) = Dialog::test(
                1,
                DialogRequest::Alert {
                    message: String::new(),
                    title: None,
                },
            );
            send.try_send(ToDialogs::Open(dialog)).unwrap();
            queue.update(cx, |queue, cx| queue.start("daily.ts".into(), messages, cx));
            cx.run_until_parked();
            queue.read_with(cx, |queue, _| queue.active().unwrap().reply_id)
        };
        let previous = open(cx);
        let current = open(cx);
        queue.update(cx, |queue, cx| {
            assert!(!queue.reply(previous, DialogReply::Accept { text: None }, cx));
            assert!(!queue.reply(
                current,
                DialogReply::Accept {
                    text: Some("unexpected".into())
                },
                cx
            ));
            assert!(queue.reply(current, DialogReply::Accept { text: None }, cx));
        });
    }

    #[gpui::test]
    fn only_the_first_valid_reply_to_the_active_dialog_wins(cx: &mut gpui::TestAppContext) {
        let (send, messages) = async_channel::unbounded();
        let queue = cx.new(|cx| {
            let mut queue = DialogQueue::default();
            queue.start("daily.ts".into(), messages, cx);
            queue
        });
        let (choose, answer) = Dialog::test(
            1,
            DialogRequest::Choose {
                message: String::new(),
                title: None,
                choices: vec!["A".into()],
            },
        );
        let alert = || DialogRequest::Alert {
            message: String::new(),
            title: None,
        };
        let (next, second) = Dialog::test(2, alert());
        let (last, _) = Dialog::test(3, alert());
        let (first, other, close) = (choose.reply_id, next.reply_id, next.id);
        for dialog in [choose, next, last] {
            send.try_send(ToDialogs::Open(dialog)).unwrap();
        }
        cx.run_until_parked();
        queue.update(cx, |queue, cx| {
            assert_eq!(queue.active().unwrap().reply_id, first);
            assert!(!queue.reply(other, DialogReply::Accept { text: None }, cx));
            assert!(!queue.reply(first, DialogReply::Pick(1), cx));
            assert!(!queue.reply(first, DialogReply::Accept { text: None }, cx));
            assert!(queue.reply(first, DialogReply::Pick(0), cx));
            assert!(!queue.reply(first, DialogReply::Cancel, cx));
            assert_eq!(answer(), Some(serde_json::json!(0)));
            assert!(!queue.reply(other, DialogReply::Cancel, cx));
            assert_eq!(second(), None);
        });
        send.try_send(ToDialogs::Close(close)).unwrap();
        cx.run_until_parked();
        queue.update(cx, |queue, cx| {
            assert_ne!(queue.active().unwrap().reply_id, other);
            queue.end(cx);
            assert!(!queue.waiting());
        });
    }
}
