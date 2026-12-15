//! Bound both carrier and reassembled display-control messages.
use ironrdp::{
    core::AsAny,
    displaycontrol::client::DisplayControlClient,
    dvc::{DvcClientProcessor, DvcMessage, DvcProcessor},
    pdu::PduResult,
};

pub struct BoundedDisplay(DisplayControlClient);

impl BoundedDisplay {
    pub fn new() -> Self {
        Self(DisplayControlClient::new(|_| Ok(Vec::new())))
    }
}

impl AsAny for BoundedDisplay {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl DvcProcessor for BoundedDisplay {
    fn channel_name(&self) -> &str {
        self.0.channel_name()
    }
    fn max_message_size(&self) -> Option<usize> {
        Some(16 * 1024)
    }
    fn start(&mut self, id: u32) -> PduResult<Vec<DvcMessage>> {
        self.0.start(id)
    }
    fn process(&mut self, id: u32, bytes: &[u8]) -> PduResult<Vec<DvcMessage>> {
        self.0.process(id, bytes)
    }
    fn close(&mut self, id: u32) {
        self.0.close(id);
    }
}
impl DvcClientProcessor for BoundedDisplay {}

pub fn ready(stage: &ironrdp::session::ActiveStage) -> bool {
    stage
        .get_dvc::<BoundedDisplay>()
        .is_some_and(|channel| channel.processor().0.ready())
}

pub fn resize(
    stage: &mut ironrdp::session::ActiveStage,
    size: [u16; 2],
) -> Option<anyhow::Result<Vec<u8>>> {
    let channel = stage.get_dvc::<BoundedDisplay>()?;
    if !channel.processor().0.ready() {
        return None;
    }
    let messages = channel.processor().0.encode_single_primary_monitor(
        channel.channel_id(),
        u32::from(size[0]),
        u32::from(size[1]),
        None,
        None,
    );
    Some(messages.map_err(anyhow::Error::from).and_then(|messages| {
        stage
            .encode_dvc_messages(messages)
            .map_err(anyhow::Error::from)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp::{
        core::encode_vec,
        dvc::{
            DrdynvcClient,
            pdu::{
                CapabilitiesRequestPdu, CapsVersion, CreateRequestPdu, DataFirstPdu,
                DrdynvcDataPdu, DrdynvcServerPdu,
            },
        },
        svc::SvcProcessor,
    };

    #[test]
    fn oversized_display_message_is_rejected_before_reassembly() {
        let name = BoundedDisplay::new().channel_name().to_owned();
        let mut channel = DrdynvcClient::new()
            .with_max_transport_message_size(1024 * 1024)
            .with_dynamic_channel(BoundedDisplay::new());
        for pdu in [
            DrdynvcServerPdu::Capabilities(CapabilitiesRequestPdu::new(CapsVersion::V1, None)),
            DrdynvcServerPdu::Create(CreateRequestPdu::new(7, name)),
        ] {
            channel.process(&encode_vec(&pdu).unwrap()).unwrap();
        }
        let pdu = DrdynvcServerPdu::Data(DrdynvcDataPdu::DataFirst(DataFirstPdu::new(
            7,
            16 * 1024 + 1,
            Vec::new(),
        )));
        assert!(channel.process(&encode_vec(&pdu).unwrap()).is_err());
        assert!(channel.process(&vec![0; 1024 * 1024 + 1]).is_err());
    }
}
