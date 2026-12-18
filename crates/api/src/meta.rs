//! `/v1/meta`: server version and capabilities, used by clients to adapt to
//! instances running different versions.

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::role::Role;
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct Meta {
    name: &'static str,
    version: &'static str,
    api_version: &'static str,
    roles: Vec<Role>,
}

pub(crate) async fn meta(State(state): State<AppState>) -> Json<Meta> {
    Json(Meta {
        name: "tempro",
        version: state.version,
        api_version: "v1",
        roles: state.roles.iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    use crate::test_support::get;
    use crate::{AppState, RoleSet};

    #[tokio::test]
    async fn meta_reports_version_and_roles() {
        let roles: RoleSet = "api,worker".parse().expect("valid roles");
        let (status, body) = get(AppState::new("1.2.3", roles), "/v1/meta").await;
        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_slice(&body).expect("valid JSON");
        assert_eq!(
            body,
            json!({
                "name": "tempro",
                "version": "1.2.3",
                "api_version": "v1",
                "roles": ["api", "worker"]
            })
        );
    }
}
