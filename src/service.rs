use std::sync::Arc;

use crate::{
    asset_storage::AssetStorage,
    database::{
        IdentityDb,
        admins::AdminsDb,
        users::{self, CreateUserData, UpdateUserData, UsersDb},
    },
    message_queue::{DeletionMessage, DeletionsPublisher},
    service::identity::{
        AdminEmail, BasicUserData, BasicUsersData, CreateUserReq, Empty, FullUserData,
        GetFullUserReq, NotifyUploadImageReq, RemoveImageReq, SearchUsersPage, SearchUsersReq,
        UpdatePasswordReq, UpdateUserReq, UploadImageData, UploadImageReq, UserId, UserIds,
        VerifiedAccount, VerifyPasswordReq, identity_server::Identity, verified_account::Account,
    },
    util,
};

pub mod identity {
    tonic::include_proto!("identity");
}

use tonic::{Request, Response, Status};

pub struct IdentityService {
    db: IdentityDb,
    asset_storage: Arc<AssetStorage>,
    deletions_publisher: DeletionsPublisher,
}

fn check_upload_owner(image_id: &str, user_id: i64) -> Result<(), Status> {
    let owner_id = image_id.split("/").next().map(|v| v.parse::<i64>());
    let owner_id = match owner_id {
        Some(v) => {
            if let Ok(id) = v {
                id
            } else {
                return Err(Status::invalid_argument("invalid arg"));
            }
        }
        None => return Err(Status::invalid_argument("invalid arg")),
    };
    if user_id != owner_id {
        return Err(Status::unauthenticated("not owner"));
    }
    Ok(())
}

impl IdentityService {
    pub fn new(
        db: IdentityDb,
        asset_storage: Arc<AssetStorage>,
        deletions_publisher: DeletionsPublisher,
    ) -> Self {
        IdentityService {
            db,
            asset_storage,
            deletions_publisher,
        }
    }

    fn to_basic_user_data(&self, user: users::BasicUserData) -> BasicUserData {
        BasicUserData {
            user_id: user.user_id,
            username: user.username,
            avatar_url: user
                .avatar_id
                .map(|v| self.asset_storage.prepare_asset_url(&v)),
        }
    }

    fn to_full_user_data(&self, user: users::FullUserData) -> FullUserData {
        FullUserData {
            user_id: user.user_id,
            username: user.username,
            email: user.email,
            avatar_url: user
                .avatar_id
                .map(|v| self.asset_storage.prepare_asset_url(&v)),
            banner_url: user
                .banner_id
                .map(|v| self.asset_storage.prepare_asset_url(&v)),
            first_name: user.first_name,
            last_name: user.last_name,
            bio: user.bio,
            country: user.country,
            city: user.city,
            created_at: user.created_at.unwrap(),
        }
    }
}

#[tonic::async_trait]
impl Identity for IdentityService {
    async fn get_basic_users(
        &self,
        req: Request<UserIds>,
    ) -> Result<Response<BasicUsersData>, Status> {
        let req = req.into_inner();
        let users = match self.db.get_basic_users(&req.user_ids).await {
            Ok(v) => v.into_iter().map(|v| self.to_basic_user_data(v)).collect(),
            Err(e) => return Err(Status::from_error(Box::new(e))),
        };

        Ok(Response::new(BasicUsersData { users }))
    }

    async fn get_full_user(
        &self,
        req: Request<GetFullUserReq>,
    ) -> Result<Response<FullUserData>, Status> {
        let req = req.into_inner();
        let user = match self.db.get_full_user(req.user_id, req.with_email).await {
            Ok(v) => self.to_full_user_data(v),
            Err(e) => return Err(Status::from_error(Box::new(e))),
        };

        Ok(Response::new(user))
    }

    async fn get_basic_user(
        &self,
        req: Request<UserId>,
    ) -> Result<Response<BasicUserData>, Status> {
        let req = req.into_inner();
        let user = match self.db.get_basic_user(req.user_id).await {
            Ok(v) => self.to_basic_user_data(v),
            Err(e) => return Err(Status::from_error(Box::new(e))),
        };

        Ok(Response::new(user))
    }

    async fn create_user(&self, req: Request<CreateUserReq>) -> Result<Response<UserId>, Status> {
        let req = req.into_inner();

        let data = CreateUserData {
            username: req.username,
            email: req.email,
            password: req.password,
            first_name: req.first_name,
            last_name: req.last_name,
        };
        let user_id = self.db.create_user(&data).await;
        let user_id = match user_id {
            Ok(v) => UserId { user_id: v },
            Err(e) => {
                if let Some(e) = e.downcast_ref::<sqlx::Error>()
                    && let Some(de) = e.as_database_error()
                    && de.is_unique_violation()
                {
                    return Err(Status::already_exists("Conflict"));
                }
                if let Some(sqlx::Error::InvalidArgument(_)) = e.downcast_ref::<sqlx::Error>() {
                    return Err(Status::already_exists("Conflict"));
                }
                return Err(Status::from_error(e.into()));
            }
        };

        Ok(Response::new(user_id))
    }

    async fn delete_user(&self, req: Request<UserId>) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();

        self.deletions_publisher
            .send_deletion(DeletionMessage::User(req.user_id))
            .await
            .map_err(|_| Status::internal("failed to send user deletion"))?;

        let res = self.db.delete_user(req.user_id).await;
        match res {
            Ok(_) => Ok(Response::new(Empty {})),
            Err(e) => Err(Status::from_error(Box::new(e))),
        }
    }

    async fn update_user(&self, req: Request<UpdateUserReq>) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();

        let data = UpdateUserData {
            username: req.username,
            email: req.email,
            first_name: req.first_name,
            last_name: req.last_name,
            bio: req.bio,
            country: req.country,
            city: req.city,
        };
        let res = self.db.update_user(req.user_id, &data).await;

        match res {
            Ok(_) => Ok(Response::new(Empty {})),
            Err(e) => {
                if let Some(de) = e.as_database_error()
                    && de.is_unique_violation()
                {
                    return Err(Status::already_exists("Conflict"));
                }
                if let sqlx::Error::InvalidArgument(_) = e {
                    return Err(Status::already_exists("Conflict"));
                }
                Err(Status::from_error(Box::new(e)))
            }
        }
    }

    async fn request_upload_image(
        &self,
        req: Request<UploadImageReq>,
    ) -> Result<Response<UploadImageData>, Status> {
        let req = req.into_inner();

        let (upload_url, image_id) = self
            .asset_storage
            .get_upload_url(&req.mime_type, req.user_id)
            .await
            .map_err(|_| Status::internal("failed to get upload url"))?;

        Ok(Response::new(UploadImageData {
            upload_url,
            image_id,
        }))
    }

    async fn notify_upload_avatar(
        &self,
        req: Request<NotifyUploadImageReq>,
    ) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();
        check_upload_owner(&req.image_id, req.user_id)?;

        let old_id = self
            .db
            .update_avatar(req.user_id, Some(&req.image_id))
            .await
            .map_err(|e| Status::from_error(Box::new(e)))?;

        util::assets::remove_asset(Arc::clone(&self.asset_storage), old_id);
        Ok(Response::new(Empty {}))
    }

    async fn remove_avatar(&self, req: Request<RemoveImageReq>) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();

        let old_id = self
            .db
            .update_avatar(req.user_id, None)
            .await
            .map_err(|e| Status::from_error(Box::new(e)))?;

        util::assets::remove_asset(Arc::clone(&self.asset_storage), old_id);
        Ok(Response::new(Empty {}))
    }

    async fn notify_upload_banner(
        &self,
        req: Request<NotifyUploadImageReq>,
    ) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();
        check_upload_owner(&req.image_id, req.user_id)?;

        let old_id = self
            .db
            .update_banner(req.user_id, Some(&req.image_id))
            .await
            .map_err(|e| Status::from_error(Box::new(e)))?;

        util::assets::remove_asset(Arc::clone(&self.asset_storage), old_id);
        Ok(Response::new(Empty {}))
    }

    async fn remove_banner(&self, req: Request<RemoveImageReq>) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();

        let old_id = self
            .db
            .update_banner(req.user_id, None)
            .await
            .map_err(|e| Status::from_error(Box::new(e)))?;

        util::assets::remove_asset(Arc::clone(&self.asset_storage), old_id);
        Ok(Response::new(Empty {}))
    }

    async fn update_password(
        &self,
        req: Request<UpdatePasswordReq>,
    ) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();

        let res = self
            .db
            .update_password(req.user_id, &req.old_password, &req.new_password)
            .await;

        if let Err(e) = res {
            if let sqlx::Error::InvalidArgument(_) = e {
                return Err(Status::invalid_argument("failed to handle password"));
            } else {
                return Err(Status::internal("failed to update password"));
            }
        }

        Ok(Response::new(Empty {}))
    }

    async fn verify_password(
        &self,
        req: Request<VerifyPasswordReq>,
    ) -> Result<Response<VerifiedAccount>, Status> {
        let req = req.into_inner();

        let account = match self.db.verify_password(&req.login, &req.password).await {
            Ok(user_id) => Account::UserId(user_id),
            Err(_) => {
                let admin_email = self
                    .db
                    .verify_admin_password(&req.login, &req.password)
                    .await
                    .map_err(|e| Status::from_error(e.into()))?;
                Account::AdminEmail(admin_email)
            }
        };

        Ok(Response::new(VerifiedAccount {
            account: Some(account),
        }))
    }

    async fn check_admin(&self, req: Request<AdminEmail>) -> Result<Response<Empty>, Status> {
        let req = req.into_inner();

        match self.db.check_admin(&req.email).await {
            Ok(_) => Ok(Response::new(Empty {})),
            Err(sqlx::Error::RowNotFound) => Err(Status::not_found("admin not found")),
            Err(e) => Err(Status::from_error(Box::new(e))),
        }
    }

    async fn search_users(
        &self,
        req: Request<SearchUsersReq>,
    ) -> Result<Response<SearchUsersPage>, Status> {
        let req = req.into_inner();

        let users = self
            .db
            .search_users(&req.search_token, req.limit, req.last_id)
            .await
            .map_err(|_| Status::internal("failed to search users"))?;

        let last_id = users
            .last()
            .filter(|_| users.len() as i64 >= req.limit)
            .map(|v| v.ranking_id);
        let users = users
            .into_iter()
            .map(|item| BasicUserData {
                user_id: item.user.user_id,
                username: item.user.username,
                avatar_url: item
                    .user
                    .avatar_id
                    .map(|v| self.asset_storage.prepare_asset_url(&v)),
            })
            .collect();

        Ok(Response::new(SearchUsersPage { last_id, users }))
    }
}
