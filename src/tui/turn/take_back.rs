use super::super::undo::restore_steered;
use super::super::*;

impl App {
    pub(in crate::tui) fn take_waiting_back(&mut self) -> bool {
        if !self.editor.is_empty() && self.taken_back.as_deref() != Some(self.editor.text()) {
            if let Some(text) = self.taken_back.take() {
                self.controls
                    .steer
                    .borrow_mut()
                    .push_back((text.clone(), Vec::new()));
                self.queued.push(text);
            }
            return false;
        }
        if self.queued.is_empty() {
            self.taken_back = None;
            return false;
        }
        let waiting = self.controls.steer.borrow().len();
        if self.queued.len() > waiting {
            self.show_sent();
        }
        let Some(text) = self.queued.pop() else {
            self.taken_back = None;
            return false;
        };
        let images = self
            .controls
            .steer
            .borrow_mut()
            .pop_back()
            .map(|(_, images)| images)
            .unwrap_or_default();
        if self.editor.is_empty() {
            restore_steered(&mut self.editor, vec![(text, images)]);
        } else {
            prepend(&mut self.editor, &text, &images);
        }
        self.taken_back = Some(self.editor.text().to_string());
        true
    }

    pub(in crate::tui) fn drop_waiting(&mut self) -> bool {
        let waiting = self.controls.steer.borrow().len();
        if self.queued.len() > waiting {
            self.show_sent();
        }
        if self.queued.pop().is_none() {
            return false;
        }
        self.controls.steer.borrow_mut().pop_back();
        self.notice("Cancelled the waiting message.");
        true
    }
}

fn prepend(editor: &mut Editor, text: &str, images: &[Image]) {
    editor.select_all();
    editor.left();
    let mut rest = text;
    let mut placed = vec![false; images.len()];
    loop {
        let mut next: Option<(usize, usize)> = None;
        for (i, image) in images.iter().enumerate() {
            if placed[i] {
                continue;
            }
            if let Some(at) = rest.find(image.label.as_str())
                && next.is_none_or(|(best, _)| at < best)
            {
                next = Some((at, i));
            }
        }
        let Some((at, i)) = next else { break };
        editor.insert(&rest[..at]);
        editor.insert_image(images[i].label.clone(), images[i].url.clone());
        rest = &rest[at + images[i].label.len()..];
        placed[i] = true;
    }
    editor.insert(rest);
    for (image, done) in images.iter().zip(placed) {
        if !done {
            editor.attach(image.url.clone());
        }
    }
    editor.insert("\n\n");
}
