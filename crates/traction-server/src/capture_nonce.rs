//! The Capture Nonce (Step 3b S2): issued in the heartbeat reply, rotated
//! daily per device, every issued nonce kept in `capture_nonces`
//! (`DELETE /v1/me` removes them). The daemon derives its scheduled capture
//! times from it with `traction_core::next_slot`; the submission check
//! (S3) recomputes them from the stored nonce.

use sqlx::PgConnection;
use traction_core::{CAPTURE_NONCE_LEN, CaptureNonce};

/// The device's current nonce: the newest one issued less than
/// `rotation_ms` ago, or a freshly drawn one. Call inside the heartbeat's
/// transaction, which already holds the device's advisory lock, so two
/// heartbeats never issue two nonces for one period.
pub async fn current_or_issue(
    conn: &mut PgConnection,
    device_id: &str,
    now_ms: u64,
    rotation_ms: u64,
) -> Result<CaptureNonce, sqlx::Error> {
    let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let floor = now.saturating_sub(i64::try_from(rotation_ms).unwrap_or(i64::MAX));
    let existing: Option<(String, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT id, nonce, issued_at_ms FROM capture_nonces
         WHERE device_id = $1 AND issued_at_ms > $2
         ORDER BY issued_at_ms DESC LIMIT 1",
    )
    .bind(device_id)
    .bind(floor)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((id, nonce, issued_at_ms)) = existing
        && let Ok(key) = <[u8; CAPTURE_NONCE_LEN]>::try_from(nonce.as_slice())
    {
        return Ok(CaptureNonce {
            id,
            nonce: CaptureNonce::hex(&key),
            issued_at_ms: u64::try_from(issued_at_ms).unwrap_or(0),
        });
    }
    let mut key = [0u8; CAPTURE_NONCE_LEN];
    getrandom::fill(&mut key).expect("the OS random source is available");
    let mut id_bytes = [0u8; 8];
    getrandom::fill(&mut id_bytes).expect("the OS random source is available");
    let id = format!(
        "cn-{}",
        id_bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    sqlx::query(
        "INSERT INTO capture_nonces (id, device_id, nonce, issued_at_ms)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&id)
    .bind(device_id)
    .bind(key.as_slice())
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(CaptureNonce {
        id,
        nonce: CaptureNonce::hex(&key),
        issued_at_ms: now_ms,
    })
}
