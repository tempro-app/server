//! The core ports, implemented by delegating to the engine.

/// Implements the core ports for a store type with an `engine` field.
macro_rules! impl_ports {
    ($store:ty) => {
        impl tempro_core::BookingStore for $store {
            async fn book(
                &self,
                request: tempro_core::BookRequest,
            ) -> Result<tempro_core::CommandOutcome, tempro_core::StorageError> {
                self.engine.book(request).await
            }

            async fn reschedule(
                &self,
                request: tempro_core::RescheduleRequest,
            ) -> Result<tempro_core::CommandOutcome, tempro_core::StorageError> {
                self.engine.reschedule(request).await
            }

            async fn cancel(
                &self,
                request: tempro_core::CancelRequest,
            ) -> Result<tempro_core::CommandOutcome, tempro_core::StorageError> {
                self.engine.cancel(request).await
            }
        }

        impl tempro_core::BlockStore for $store {
            async fn create_block(
                &self,
                request: tempro_core::BlockRequest,
            ) -> Result<tempro_core::BlockOutcome, tempro_core::StorageError> {
                self.engine.create_block(request).await
            }
        }

        impl tempro_core::AgendaReader for $store {
            async fn load_agenda(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
                window: tempro_core::TimeRange,
            ) -> Result<tempro_core::LoadedAgenda, tempro_core::StorageError> {
                self.engine.load_agenda(tenant, staff, window).await
            }
        }

        impl tempro_core::StaffRegistry for $store {
            async fn create_tenant(
                &self,
                tenant: tempro_core::TenantId,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.create_tenant(tenant).await
            }

            async fn create_staff(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.create_staff(tenant, staff).await
            }

            async fn config_version(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
            ) -> Result<u64, tempro_core::StorageError> {
                self.engine.config_version(tenant, staff).await
            }

            async fn bump_config_version(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
            ) -> Result<u64, tempro_core::StorageError> {
                self.engine.bump_config_version(tenant, staff).await
            }
        }

        impl tempro_core::BusinessDirectory for $store {
            async fn find_tenant(
                &self,
                slug: &tempro_core::Slug,
            ) -> Result<Option<tempro_core::TenantId>, tempro_core::StorageError> {
                self.engine.find_tenant(slug).await
            }

            async fn load_business(
                &self,
                tenant: tempro_core::TenantId,
            ) -> Result<Option<tempro_core::Business>, tempro_core::StorageError> {
                self.engine.load_business(tenant).await
            }

            async fn load_agendas(
                &self,
                tenant: tempro_core::TenantId,
                staff: Vec<tempro_core::StaffId>,
                window: tempro_core::TimeRange,
            ) -> Result<Vec<tempro_core::LoadedAgenda>, tempro_core::StorageError> {
                self.engine.load_agendas(tenant, &staff, window).await
            }
        }

        impl tempro_core::BusinessConfigStore for $store {
            async fn save_settings(
                &self,
                tenant: tempro_core::TenantId,
                settings: tempro_core::BusinessSettings,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.save_settings(tenant, &settings).await
            }

            async fn save_service(
                &self,
                tenant: tempro_core::TenantId,
                service: tempro_core::Service,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.save_service(tenant, &service).await
            }

            async fn save_professional(
                &self,
                tenant: tempro_core::TenantId,
                professional: tempro_core::Professional,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.save_professional(tenant, &professional).await
            }
        }

        impl tempro_core::ConfigurationStore for $store {
            async fn load_configuration(
                &self,
                tenant: tempro_core::TenantId,
            ) -> Result<Option<tempro_core::Configuration>, tempro_core::StorageError> {
                self.engine.load_configuration(tenant).await
            }

            async fn change_configuration(
                &self,
                tenant: tempro_core::TenantId,
                based_on: u64,
                change: tempro_core::ConfigurationChange,
            ) -> Result<tempro_core::ConfigurationSaved, tempro_core::StorageError> {
                self.engine
                    .change_configuration(tenant, based_on, change)
                    .await
            }

            async fn change_settings(
                &self,
                tenant: tempro_core::TenantId,
                actor: tempro_core::UserId,
                based_on: u64,
                change: tempro_core::SettingsChange,
            ) -> Result<tempro_core::ConfigurationSaved, tempro_core::StorageError> {
                self.engine
                    .change_settings(tenant, actor, based_on, change)
                    .await
            }
        }

        impl tempro_core::BookingDirectory for $store {
            async fn find_by_token(
                &self,
                tenant: tempro_core::TenantId,
                token: tempro_core::ManageTokenHash,
            ) -> Result<Option<tempro_core::BookingDetails>, tempro_core::StorageError> {
                self.engine.find_by_token(tenant, token).await
            }

            async fn find_booking(
                &self,
                tenant: tempro_core::TenantId,
                booking: tempro_core::BookingId,
            ) -> Result<Option<tempro_core::BookingDetails>, tempro_core::StorageError> {
                self.engine.find_booking(tenant, booking).await
            }

            async fn find_replay(
                &self,
                tenant: tempro_core::TenantId,
                operation: tempro_core::Operation,
                request: tempro_core::IdempotencyRequest,
                now: jiff::Timestamp,
            ) -> Result<Option<tempro_core::AppointmentView>, tempro_core::StorageError> {
                self.engine
                    .find_replay(tenant, operation, &request, now)
                    .await
            }
        }

        impl tempro_core::BookingEmailStore for $store {
            async fn prepare_email(
                &self,
                request: tempro_core::EmailRequest,
            ) -> Result<tempro_core::EmailDecision, tempro_core::StorageError> {
                self.engine.prepare_email(&request).await
            }
        }

        impl tempro_core::JobQueue for $store {
            async fn enqueue(
                &self,
                tenant: tempro_core::TenantId,
                jobs: Vec<tempro_core::NewJob>,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.enqueue(tenant, &jobs).await
            }

            async fn claim(
                &self,
                request: tempro_core::ClaimRequest,
            ) -> Result<tempro_core::ClaimedJobs, tempro_core::StorageError> {
                self.engine.claim(&request).await
            }

            async fn complete(
                &self,
                claim: tempro_core::JobClaim,
            ) -> Result<tempro_core::Settlement, tempro_core::StorageError> {
                self.engine.complete(claim).await
            }

            async fn retry(
                &self,
                claim: tempro_core::JobClaim,
                run_at: jiff::Timestamp,
                error: tempro_core::JobErrorCode,
            ) -> Result<tempro_core::Settlement, tempro_core::StorageError> {
                self.engine.retry(claim, run_at, error).await
            }

            async fn fail(
                &self,
                claim: tempro_core::JobClaim,
                now: jiff::Timestamp,
                error: tempro_core::JobErrorCode,
            ) -> Result<tempro_core::Settlement, tempro_core::StorageError> {
                self.engine.fail(claim, now, error).await
            }
        }

        impl tempro_core::StorageHealth for $store {
            async fn ping(&self) -> Result<(), tempro_core::StorageError> {
                self.engine.ping().await
            }
        }
    };
}

pub(crate) use impl_ports;
