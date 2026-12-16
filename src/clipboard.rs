//! Text-only CLIPRDR. Local data is offered only on an explicit Paste action.
//! No OS clipboard handles, file transfer, HTML, images, or ambient clipboard reads.
use ironrdp::{
    cliprdr::{CliprdrClient, backend::CliprdrBackend, pdu::*},
    core::{AsAny, IntoOwned},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

pub const TEXT_LIMIT: usize = 256 * 1024;
#[derive(Debug)]
pub enum Action {
    OfferEmpty,
    SendData(ClipboardFormatId),
    PasteReady,
    PasteRejected,
    RequestRemote,
    RemoteText(Zeroizing<String>),
}

#[derive(Debug)]
pub struct Backend {
    actions: mpsc::Sender<Action>,
    focused: Arc<AtomicBool>,
    text: Zeroizing<String>,
    paste_pending: bool,
    remote_pending: bool,
}
impl AsAny for Backend {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
impl Backend {
    pub fn new(actions: mpsc::Sender<Action>, focused: Arc<AtomicBool>) -> Self {
        Self {
            actions,
            focused,
            text: Zeroizing::new(String::new()),
            paste_pending: false,
            remote_pending: false,
        }
    }
    pub fn offer(&mut self, text: String) -> bool {
        if text.len() > TEXT_LIMIT
            || text.contains('\0')
            || self.paste_pending
            || !self.focused.load(Ordering::Relaxed)
        {
            return false;
        }
        let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
        if normalized.len() > TEXT_LIMIT {
            return false;
        }
        self.text = Zeroizing::new(normalized);
        self.paste_pending = true;
        true
    }
    fn emit(&self, action: Action) {
        let _ = self.actions.try_send(action);
    }
}
impl CliprdrBackend for Backend {
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {
        self.emit(Action::OfferEmpty);
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if self.focused.load(Ordering::Relaxed)
            && !self.remote_pending
            && formats
                .iter()
                .any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT)
        {
            self.remote_pending = true;
            self.emit(Action::RequestRemote);
        }
    }
    fn on_format_list_response(&mut self, ok: bool) {
        if self.paste_pending {
            self.paste_pending = false;
            if ok && self.focused.load(Ordering::Relaxed) {
                self.emit(Action::PasteReady);
            } else {
                self.emit(Action::PasteRejected);
            }
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        // Handled by the session via a typed action, keeping all outgoing PDUs
        // on the same ordered connection as input.
        self.emit(Action::SendData(request.format));
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if !self.remote_pending {
            return;
        }
        self.remote_pending = false;
        if !response.is_error()
            && self.focused.load(Ordering::Relaxed)
            && let Some(text) = decode_text(response.data())
        {
            self.emit(Action::RemoteText(Zeroizing::new(text)));
        }
    }
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

pub fn decode_text(bytes: &[u8]) -> Option<String> {
    if bytes.len() > TEXT_LIMIT * 2 + 2
        || bytes.len() < 2
        || !bytes.len().is_multiple_of(2)
        || !bytes.ends_with(&[0, 0])
    {
        return None;
    }
    let units: Vec<_> = bytes[..bytes.len() - 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    if units.contains(&0) {
        return None;
    }
    let text = String::from_utf16(&units).ok()?.replace("\r\n", "\n");
    (text.len() <= TEXT_LIMIT).then_some(text)
}

pub fn formats() -> [ClipboardFormat; 1] {
    [ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]
}
pub fn response(client: &CliprdrClient, format: ClipboardFormatId) -> OwnedFormatDataResponse {
    match client.downcast_backend::<Backend>() {
        Some(backend)
            if backend.focused.load(Ordering::Relaxed)
                && format == ClipboardFormatId::CF_UNICODETEXT =>
        {
            FormatDataResponse::new_unicode_string(&backend.text).into_owned()
        }
        _ => FormatDataResponse::new_error().into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_roundtrips_through_real_cliprdr_pdus_in_both_directions() {
        use ironrdp::{
            cliprdr::CliprdrServer,
            svc::{SvcMessage, SvcProcessor},
        };
        fn transfer(messages: Vec<SvcMessage>, peer: &mut impl SvcProcessor) -> Vec<SvcMessage> {
            messages
                .into_iter()
                .flat_map(|message| {
                    peer.process(&message.encode_unframed_pdu().unwrap())
                        .unwrap()
                })
                .collect()
        }
        let focused = Arc::new(AtomicBool::new(true));
        let (ctx, mut crx) = mpsc::channel(16);
        let (stx, mut srx) = mpsc::channel(16);
        let mut client = CliprdrClient::new(Box::new(Backend::new(ctx, focused.clone())));
        let mut server = CliprdrServer::new(Box::new(Backend::new(stx, focused)));
        transfer(server.start().unwrap(), &mut client);
        assert!(matches!(crx.try_recv(), Ok(Action::OfferEmpty)));
        let reply = transfer(client.initiate_copy(&[]).unwrap().into(), &mut server);
        transfer(reply, &mut client);
        assert!(client.is_ready() && server.is_ready());

        assert!(
            client
                .downcast_backend_mut::<Backend>()
                .unwrap()
                .offer("local λ".into())
        );
        let reply = transfer(
            client.initiate_copy(&formats()).unwrap().into(),
            &mut server,
        );
        transfer(reply, &mut client);
        assert!(matches!(crx.try_recv(), Ok(Action::PasteReady)));
        assert!(matches!(srx.try_recv(), Ok(Action::RequestRemote)));
        transfer(
            server
                .initiate_paste(ClipboardFormatId::CF_UNICODETEXT)
                .unwrap()
                .into(),
            &mut client,
        );
        let Ok(Action::SendData(format)) = crx.try_recv() else {
            panic!("missing text request")
        };
        let data = client
            .submit_format_data(response(&client, format))
            .unwrap();
        transfer(data.into(), &mut server);
        assert!(matches!(srx.try_recv(),Ok(Action::RemoteText(text)) if *text=="local λ"));

        assert!(
            server
                .downcast_backend_mut::<Backend>()
                .unwrap()
                .offer("remote\ntext".into())
        );
        let reply = transfer(
            server.initiate_copy(&formats()).unwrap().into(),
            &mut client,
        );
        transfer(reply, &mut server);
        assert!(matches!(crx.try_recv(), Ok(Action::RequestRemote)));
        transfer(
            client
                .initiate_paste(ClipboardFormatId::CF_UNICODETEXT)
                .unwrap()
                .into(),
            &mut server,
        );
        // Skip the server's accepted-offer notification; only the data request
        // drives a response, just as the production session dispatcher does.
        let format = std::iter::from_fn(|| srx.try_recv().ok())
            .find_map(|action| {
                if let Action::SendData(format) = action {
                    Some(format)
                } else {
                    None
                }
            })
            .expect("missing server text request");
        let text = FormatDataResponse::new_unicode_string("remote\r\ntext").into_owned();
        transfer(server.submit_format_data(text).unwrap().into(), &mut client);
        assert_eq!(format, ClipboardFormatId::CF_UNICODETEXT);
        assert!(matches!(crx.try_recv(),Ok(Action::RemoteText(text)) if *text=="remote\ntext"));
    }
    #[test]
    fn remote_clipboard_rejects_oversize_invalid_utf16_and_nonterminated_text() {
        assert_eq!(decode_text(&[b'a', 0, 0, 0]), Some("a".into()));
        for bytes in [
            vec![0, 0xd8, 0, 0],
            vec![b'a', 0],
            vec![0; TEXT_LIMIT * 2 + 4],
            vec![0, 0, 1],
        ] {
            assert!(decode_text(&bytes).is_none());
        }
    }
    #[test]
    fn clipboard_requires_capture_and_paste_waits_for_remote_acceptance() {
        let (tx, mut rx) = mpsc::channel(16);
        let focused = Arc::new(AtomicBool::new(false));
        let mut backend = Backend::new(tx, focused.clone());
        assert!(!backend.offer("private".into()));
        backend.on_remote_copy(&formats());
        assert!(rx.try_recv().is_err());
        focused.store(true, Ordering::Relaxed);
        assert!(backend.offer("local".into()));
        assert!(rx.try_recv().is_err());
        backend.on_format_list_response(true);
        assert!(matches!(rx.try_recv(), Ok(Action::PasteReady)));
        backend.on_remote_copy(&formats());
        assert!(matches!(rx.try_recv(), Ok(Action::RequestRemote)));
        backend.on_format_data_response(FormatDataResponse::new_unicode_string("remote"));
        assert!(matches!(rx.try_recv(),Ok(Action::RemoteText(text)) if *text=="remote"));
    }
}
