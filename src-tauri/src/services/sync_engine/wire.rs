// Sync wire contract — desktop ⇄ sync server (spec module-05 §12).
//
// These are the ONLY shapes that cross the network. The sync server (Step 3b)
// implements the other side of this contract; any change here is a protocol
// change and must be made on both sides.
//
// Server obligations this contract assumes (recorded in spec §12.1):
//   * A push batch is applied atomically and idempotently (upsert by id;
//     delete of an unknown id is a no-op).
//   * Applying a Document tombstone also deletes its stored object.
//   * Notification upserts are insert-only: they must never overwrite read_at,
//     which only the portal writes.
//   * GET /sync/pull returns every inbound item still Pending server-side whose
//     virus scan has finished; acks are idempotent.

use serde::{Deserialize, Serialize};

/// Entity kinds, in foreign-key order (parents first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EntityType {
    Client,
    PortalUser,
    Matter,
    Deadline,
    IpAsset,
    Document,
    Invoice,
    Payment,
    Notification,
}

impl EntityType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "Client" => Self::Client,
            "PortalUser" => Self::PortalUser,
            "Matter" => Self::Matter,
            "Deadline" => Self::Deadline,
            "IpAsset" => Self::IpAsset,
            "Document" => Self::Document,
            "Invoice" => Self::Invoice,
            "Payment" => Self::Payment,
            "Notification" => Self::Notification,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "Client",
            Self::PortalUser => "PortalUser",
            Self::Matter => "Matter",
            Self::Deadline => "Deadline",
            Self::IpAsset => "IpAsset",
            Self::Document => "Document",
            Self::Invoice => "Invoice",
            Self::Payment => "Payment",
            Self::Notification => "Notification",
        }
    }
}

// ---------------------------------------------------------------------------
// Projected records — mirror.* rows. Field names match the PostgreSQL columns.
// ---------------------------------------------------------------------------

/// Money as a fixed two-decimal string (e.g. "11800.00") so no floating-point
/// value ever reaches the NUMERIC(14,2) mirror (spec §15.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Money(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientPublic {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortalUserPublic {
    pub id: String,
    pub client_id: String,
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
    pub status: String,
    pub last_login_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatterPublic {
    pub id: String,
    pub client_id: String,
    pub title: String,
    pub matter_type: String,
    pub status: String,
    pub opened_date: String,
    pub forum: Option<String>,
    pub jurisdiction: String,
    pub client_notes: Option<String>,
    pub responsible_attorney: Option<String>,
    pub next_deadline_date: Option<String>,
    pub next_deadline_event: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeadlinePublic {
    pub id: String,
    pub client_id: String,
    pub matter_id: String,
    pub docketing_event: String,
    pub due_date: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpAssetPublic {
    pub id: String,
    pub client_id: String,
    pub matter_id: String,
    pub asset_type: String,
    pub title: String,
    pub application_number: Option<String>,
    pub registration_number: Option<String>,
    pub filing_date: Option<String>,
    pub registration_date: Option<String>,
    pub expiry_date: Option<String>,
    pub status: String,
    pub classes: serde_json::Value,
    pub jurisdiction: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentPublic {
    pub id: String,
    pub client_id: String,
    pub matter_id: String,
    pub filename: String,
    pub category: String,
    pub mime_type: String,
    pub file_size_bytes: i64,
    pub version: i64,
    pub description: Option<String>,
    pub object_key: String,
    pub sha256: String,
    pub shared_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InvoicePublic {
    pub id: String,
    pub client_id: String,
    pub status: String,
    pub invoice_date: String,
    pub due_date: Option<String>,
    pub subtotal: Money,
    pub cgst_amount: Money,
    pub sgst_amount: Money,
    pub igst_amount: Money,
    pub total_with_tax: Money,
    pub amount_paid: Money,
    pub notes: Option<String>,
    pub pdf_object_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaymentPublic {
    pub id: String,
    pub client_id: String,
    pub invoice_id: String,
    pub amount: Money,
    pub payment_date: String,
    pub method: String,
    pub reference: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotificationPublic {
    pub id: String,
    pub client_id: String,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub matter_id: Option<String>,
    pub created_at: String,
}

/// One projected record, tagged with its entity type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "entity", content = "data")]
pub enum Record {
    Client(ClientPublic),
    PortalUser(PortalUserPublic),
    Matter(MatterPublic),
    Deadline(DeadlinePublic),
    IpAsset(IpAssetPublic),
    Document(DocumentPublic),
    Invoice(InvoicePublic),
    Payment(PaymentPublic),
    Notification(NotificationPublic),
}

impl Record {
    pub fn entity(&self) -> EntityType {
        match self {
            Record::Client(_) => EntityType::Client,
            Record::PortalUser(_) => EntityType::PortalUser,
            Record::Matter(_) => EntityType::Matter,
            Record::Deadline(_) => EntityType::Deadline,
            Record::IpAsset(_) => EntityType::IpAsset,
            Record::Document(_) => EntityType::Document,
            Record::Invoice(_) => EntityType::Invoice,
            Record::Payment(_) => EntityType::Payment,
            Record::Notification(_) => EntityType::Notification,
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Record::Client(r) => &r.id,
            Record::PortalUser(r) => &r.id,
            Record::Matter(r) => &r.id,
            Record::Deadline(r) => &r.id,
            Record::IpAsset(r) => &r.id,
            Record::Document(r) => &r.id,
            Record::Invoice(r) => &r.id,
            Record::Payment(r) => &r.id,
            Record::Notification(r) => &r.id,
        }
    }

    pub fn client_id(&self) -> &str {
        match self {
            Record::Client(r) => &r.id,
            Record::PortalUser(r) => &r.client_id,
            Record::Matter(r) => &r.client_id,
            Record::Deadline(r) => &r.client_id,
            Record::IpAsset(r) => &r.client_id,
            Record::Document(r) => &r.client_id,
            Record::Invoice(r) => &r.client_id,
            Record::Payment(r) => &r.client_id,
            Record::Notification(r) => &r.client_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum PushItem {
    Upsert { record: Record },
    Delete { entity: EntityType, id: String },
}

impl PushItem {
    pub fn key(&self) -> (EntityType, &str) {
        match self {
            PushItem::Upsert { record } => (record.entity(), record.id()),
            PushItem::Delete { entity, id } => (*entity, id),
        }
    }
}

/// POST /sync/push
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushBatch {
    pub batch_id: String,
    pub items: Vec<PushItem>,
}

/// What kind of object an upload is (POST /sync/documents).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectKind {
    Document,
    InvoicePdf,
}

impl ObjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ObjectKind::Document => "Document",
            ObjectKind::InvoicePdf => "InvoicePdf",
        }
    }
}

/// Response to POST /sync/documents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredObject {
    pub object_key: String,
}

// ---------------------------------------------------------------------------
// Inbound (GET /sync/pull) and acknowledgements (POST /sync/ack)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboundUpload {
    pub id: String,
    pub client_id: String,
    pub portal_user_id: String,
    pub matter_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub file_size_bytes: i64,
    pub sha256: String,
    pub scan_status: String,
    pub uploaded_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboundDispute {
    pub id: String,
    pub client_id: String,
    pub portal_user_id: String,
    pub invoice_id: String,
    pub reason: String,
    pub raised_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboundLogin {
    pub id: String,
    pub portal_user_id: String,
    pub client_id: String,
    pub logged_in_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PullResponse {
    #[serde(default)]
    pub uploads: Vec<InboundUpload>,
    #[serde(default)]
    pub disputes: Vec<InboundDispute>,
    #[serde(default)]
    pub logins: Vec<InboundLogin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadAck {
    pub id: String,
    /// "Ingested" | "Rejected"
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AckRequest {
    pub uploads: Vec<UploadAck>,
    pub disputes: Vec<String>,
    pub logins: Vec<String>,
}

impl AckRequest {
    pub fn is_empty(&self) -> bool {
        self.uploads.is_empty() && self.disputes.is_empty() && self.logins.is_empty()
    }
}
