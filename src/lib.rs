use std::sync::Arc;

use tonic::transport::Server;
use tower_http::trace::TraceLayer;

use crate::{
    asset_storage::AssetStorage,
    database::{
        IdentityDb,
        admins::{AdminData, AdminsDb},
    },
    message_queue::{
        DeletionMessage, DeletionsPublisher, build_deletions_consumer, handle_deletions,
    },
    service::{IdentityService, identity::identity_server::IdentityServer},
};

mod asset_storage;
pub mod config;
mod database;
mod message_queue;
mod service;
mod util;

pub async fn run(conf: config::Config) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(if cfg!(debug_assertions) {
            tracing::Level::DEBUG
        } else {
            tracing::Level::INFO
        })
        .init();

    let addr = "0.0.0.0:8080".parse()?;

    let rabbitmq_conn = lapin::Connection::connect(
        &conf.rabbitmq.addr,
        lapin::ConnectionProperties::default().enable_auto_recover(),
    )
    .await
    .expect("failed to connect to rabbitmq");
    let deletions_publisher = DeletionsPublisher::build(
        &rabbitmq_conn,
        conf.rabbitmq.deletions_exchange.clone().into(),
    )
    .await
    .expect("failed to build deletions publisher");

    let identity_db = IdentityDb::build(&conf.postgres)
        .await
        .expect("failed to connect to database");
    let admins: Vec<AdminData> = conf
        .admins
        .into_iter()
        .map(|v| AdminData {
            email: v.email,
            password: v.password,
        })
        .collect();
    let removed_admins = identity_db
        .get_removed_admins(&admins)
        .await
        .expect("failed to get removed admins");
    for email in removed_admins {
        deletions_publisher
            .send_deletion(DeletionMessage::Admin(email))
            .await
            .expect("failed to send admin deletion");
    }
    identity_db
        .sync_admins(&admins)
        .await
        .expect("failed to sync admins");
    let asset_storage = AssetStorage::build(conf.rustfs.assets_bucket.clone(), &conf.rustfs)
        .await
        .expect("failed to connect to avatar storage");
    let asset_storage = Arc::new(asset_storage);
    let identity_db = Arc::new(identity_db);

    let deletions_consumer = build_deletions_consumer(
        &rabbitmq_conn,
        conf.rabbitmq.deletions_exchange.into(),
        conf.rabbitmq.deletions_queue.into(),
    )
    .await
    .expect("failed to build deletions consumer");
    tokio::spawn(handle_deletions(
        deletions_consumer,
        Arc::clone(&identity_db),
        Arc::clone(&asset_storage),
    ));

    let identity_service = IdentityService::new(identity_db, asset_storage, deletions_publisher);

    println!("starting identity service");
    Server::builder()
        .layer(TraceLayer::new_for_grpc())
        .add_service(IdentityServer::new(identity_service))
        .serve(addr)
        .await?;

    Ok(())
}
