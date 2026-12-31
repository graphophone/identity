use lapin::{
    BasicProperties, Channel, Connection, ExchangeKind,
    options::{BasicPublishOptions, ConfirmSelectOptions, ExchangeDeclareOptions},
    types::ShortString,
};
use serde::Serialize;

pub struct DeletionsPublisher {
    channel: Channel,
    exchange_name: ShortString,
}

impl DeletionsPublisher {
    pub async fn build(conn: &Connection, exchange_name: ShortString) -> anyhow::Result<Self> {
        let channel = conn.create_channel().await?;

        channel
            .confirm_select(ConfirmSelectOptions::default())
            .await?;

        channel
            .exchange_declare(
                exchange_name.clone(),
                ExchangeKind::Fanout,
                ExchangeDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                Default::default(),
            )
            .await?;

        Ok(DeletionsPublisher {
            channel,
            exchange_name,
        })
    }

    pub async fn send_deletion(&self, message: DeletionMessage) -> anyhow::Result<()> {
        let payload = serde_json::to_vec(&message)?;

        let res = self
            .channel
            .basic_publish(
                self.exchange_name.clone(),
                "".into(),
                BasicPublishOptions::default(),
                &payload,
                BasicProperties::default().with_delivery_mode(2),
            )
            .await?
            .await?;

        if res.is_nack() {
            anyhow::bail!("failed to publish message");
        }

        Ok(())
    }
}

#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
pub enum DeletionMessage {
    User(i64),
}
