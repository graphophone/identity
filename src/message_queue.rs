use std::{sync::Arc, time::Duration};

use futures_lite::StreamExt;
use lapin::{
    BasicProperties, Channel, Connection, Consumer, ExchangeKind,
    options::{
        BasicAckOptions, BasicConsumeOptions, BasicNackOptions, BasicPublishOptions,
        BasicQosOptions, ConfirmSelectOptions, ExchangeDeclareOptions, QueueBindOptions,
        QueueDeclareOptions,
    },
    types::ShortString,
};
use serde::{Deserialize, Serialize};

use crate::{
    asset_storage::AssetStorage,
    database::{IdentityDb, users::UsersDb},
};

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

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum DeletionMessage {
    User(i64),
    Admin(String),
    Tracks(Vec<i64>),
    Playlists(Vec<i64>),
}

pub async fn build_deletions_consumer(
    conn: &Connection,
    exchange_name: ShortString,
    queue_name: ShortString,
) -> anyhow::Result<Consumer> {
    let channel = conn.create_channel().await?;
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
    channel
        .queue_declare(
            queue_name.clone(),
            QueueDeclareOptions::durable(),
            Default::default(),
        )
        .await?;
    channel
        .queue_bind(
            queue_name.clone(),
            exchange_name,
            "".into(),
            QueueBindOptions::default(),
            Default::default(),
        )
        .await?;

    channel.basic_qos(1, BasicQosOptions::default()).await?;

    let consumer = channel
        .basic_consume(
            queue_name,
            "".into(),
            BasicConsumeOptions::default(),
            Default::default(),
        )
        .await?;

    Ok(consumer)
}

async fn delete_user(
    user_id: i64,
    identity_db: &IdentityDb,
    asset_storage: &AssetStorage,
) -> anyhow::Result<()> {
    if let Some(assets) = identity_db.get_user_assets(user_id).await? {
        if let Some(avatar_id) = assets.avatar_id {
            asset_storage.remove_asset(&avatar_id).await?;
        }
        if let Some(banner_id) = assets.banner_id {
            asset_storage.remove_asset(&banner_id).await?;
        }
    }

    identity_db.delete_user(user_id).await?;

    Ok(())
}

pub async fn handle_deletions(
    mut consumer: Consumer,
    identity_db: Arc<IdentityDb>,
    asset_storage: Arc<AssetStorage>,
) {
    while let Some(message) = consumer.next().await {
        let message = match message {
            Ok(v) => v,
            Err(_) => {
                tracing::error!("failed to get deletions queue message");
                continue;
            }
        };

        let parsed_message = match serde_json::from_slice::<DeletionMessage>(&message.data) {
            Ok(v) => v,
            Err(_) => {
                tracing::error!("failed to parse deletions queue message");
                message
                    .nack(BasicNackOptions::default())
                    .await
                    .expect("failed to send nack to deletions queue");
                continue;
            }
        };

        let res = match parsed_message {
            DeletionMessage::User(user_id) => {
                delete_user(user_id, &identity_db, &asset_storage).await
            }
            DeletionMessage::Admin(_) => Ok(()),
            DeletionMessage::Tracks(_) => Ok(()),
            DeletionMessage::Playlists(_) => Ok(()),
        };
        if let Err(e) = res {
            tracing::error!("failed to handle deletion: {e}");
            tokio::time::sleep(Duration::from_secs(1)).await;
            message
                .nack(BasicNackOptions {
                    requeue: true,
                    ..Default::default()
                })
                .await
                .expect("failed to send nack to deletions queue");
            continue;
        }

        message
            .ack(BasicAckOptions::default())
            .await
            .expect("failed to send ack to deletions queue");
    }
}
