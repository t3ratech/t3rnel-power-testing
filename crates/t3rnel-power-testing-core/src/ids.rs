//! Time-ordered UUIDv7 newtype identifiers.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! id_type {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
            pub fn from_uuid(u: Uuid) -> Self {
                Self(u)
            }
            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
            pub fn parse(s: &str) -> Result<Self, uuid::Error> {
                Ok(Self(Uuid::parse_str(s)?))
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> String {
                stringify!($name).to_string()
            }

            fn json_schema(gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
                let mut schema = String::json_schema(gen);
                if let schemars::schema::Schema::Object(ref mut obj) = schema {
                    obj.format = Some("uuid".to_string());
                }
                schema
            }
        }

        #[cfg(feature = "sqlx")]
        impl sqlx::Type<sqlx::Postgres> for $name {
            fn type_info() -> sqlx::postgres::PgTypeInfo {
                <Uuid as sqlx::Type<sqlx::Postgres>>::type_info()
            }
        }

        #[cfg(feature = "sqlx")]
        impl<'q> sqlx::Encode<'q, sqlx::Postgres> for $name {
            fn encode_by_ref(
                &self,
                buf: &mut sqlx::postgres::PgArgumentBuffer,
            ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
                <Uuid as sqlx::Encode<'q, sqlx::Postgres>>::encode_by_ref(&self.0, buf)
            }

            fn produces(&self) -> Option<sqlx::postgres::PgTypeInfo> {
                Some(<Self as sqlx::Type<sqlx::Postgres>>::type_info())
            }
        }

        #[cfg(feature = "sqlx")]
        impl<'r> sqlx::Decode<'r, sqlx::Postgres> for $name {
            fn decode(
                value: sqlx::postgres::PgValueRef<'r>,
            ) -> Result<Self, sqlx::error::BoxDynError> {
                <Uuid as sqlx::Decode<'r, sqlx::Postgres>>::decode(value).map(Self)
            }
        }
    };
}

id_type!(ProjectId, "One system under test.");
id_type!(RunId, "One started campaign against one environment.");
id_type!(CycleId, "One pass of the run loop.");
id_type!(ContextId, "Squad / agent context binding.");
id_type!(AgentId, "A registered agent instance.");
id_type!(TaskId, "An A2A task.");
id_type!(EventId, "A blackboard event.");
id_type!(ClaimId, "One testable statement in the claims ledger.");
id_type!(FindingId, "A reproduced defect.");
id_type!(JourneyId, "A cross-module journey definition.");
id_type!(StateId, "A surface-model state.");
id_type!(ObservationId, "One deterministic state capture.");
id_type!(PersonaId, "A test persona / identity.");
id_type!(SurfaceId, "A way a person or program reaches the SUT.");
id_type!(HostId, "A worker host.");
id_type!(LeaseId, "A resource lease (host, profile, port, display, device).");
id_type!(DocumentId, "An ingested document.");
id_type!(TestId, "A permanent compiled test.");
id_type!(KnowledgeId, "A knowledge-pack entry.");
id_type!(ProposalId, "A knowledge-pack change proposal.");
id_type!(InboxId, "An operator inbox item.");
id_type!(ArtefactSha, "Content-addressed artefact id (SHA-512 hex).");
id_type!(ModelRouteId, "A configured model route.");
id_type!(ThreadId, "A console chat thread.");
id_type!(MessageId, "A chat message.");
id_type!(KeyId, "A stored API key / vault entry handle.");
id_type!(WaiverId, "A finding waiver.");
