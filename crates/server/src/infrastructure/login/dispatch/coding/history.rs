//! Match only actual deliveries. Refused launches never enter native history.
use super::{ProjectResult, SessionId, SqliteConnection};
use crate::infrastructure::rpi::live::Exchange;
use futures_util::TryStreamExt;
use zeroize::Zeroizing;

pub(super) async fn expected(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<Option<Vec<Exchange>>> {
    // Stream bounded rows. A larger transcript cannot fit the RPi history frame.
    let mut remaining = Exchange::MAX_BYTES;
    let mut history = Vec::new();
    let mut rows = sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
        "SELECT t.state, u.body, r.body FROM commands c
         JOIN dispatch_attempts a USING(command_id)
         JOIN turns t ON t.command_id=c.command_id
         LEFT JOIN items u ON u.session_id=c.session_id AND u.item_id=c.turn_id||'-user'
         LEFT JOIN items r ON r.session_id=c.session_id AND r.item_id=c.turn_id||'-assistant'
         WHERE c.session_id=? AND c.operation IN ('turn.start','queue.add','queue.update')
         ORDER BY u.position",
    )
    .bind(session.encode())
    .fetch(db);
    while let Some((state, prompt, answer)) = rows.try_next().await? {
        let Some(prompt) = prompt else {
            return Ok(None);
        };
        let answer = answer.unwrap_or_default();
        // Each pair also requires at least the two JSON role fields.
        let Some(left) = remaining.checked_sub(32 + prompt.len() + answer.len()) else {
            return Ok(None);
        };
        remaining = left;
        history.push(Exchange {
            state,
            prompt: Zeroizing::new(prompt),
            answer: Zeroizing::new(answer),
        });
    }
    Ok(Some(history))
}
