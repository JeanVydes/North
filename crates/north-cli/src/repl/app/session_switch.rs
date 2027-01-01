//! Live session/conversation creation and switching helpers for the REPL controller.

use crate::repl::client::ReplClient;
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{ActiveExecutionState, ConversationSummary, ReplState};

fn seeded_limit(state: &ReplState) -> Option<u64> {
    state
        .catalog
        .as_ref()
        .and_then(|cat| resolve_selection(&state.layers, cat).ok())
        .and_then(|eff| eff.binding.max_context)
}

/// Hydrates catalog, conversation list, initial tab, compaction count, and active jobs.
pub(super) async fn hydrate_session(
    client: &mut ReplClient,
    state: &mut ReplState,
    explicit_conv: Option<&str>,
) {
    match client.fetch_catalog().await {
        Ok(catalog) => {
            if let Ok(eff) = resolve_selection(&state.layers, &catalog)
                && let Some(limit) = eff.binding.max_context
            {
                state.budget.seed_limit(limit);
            }
            state.catalog = Some(catalog);
        }
        Err(err) => state.set_toast(format!("catalog error: {err}")),
    }
    if let Ok(convs) = client.list_conversations().await {
        state.known_conversations = convs;
    }
    let conv_id = explicit_conv
        .map(ToOwned::to_owned)
        .or_else(|| state.config.session.default_conversation.clone());
    match conv_id {
        Some(id) => {
            if let Err(err) = client.sync_conversation(state, &id, true).await {
                state.set_toast(format!("conversation sync error: {err}"));
            }
            let title = state
                .known_conversations
                .iter()
                .find(|c| c.id == id)
                .map_or_else(|| "repl".to_owned(), |c| c.name.clone());
            state.register_initial_tab(id.clone(), title);
            if let Ok(Some(exec_id)) = client.active_execution(&id).await {
                state.execution = Some(ActiveExecutionState::new(exec_id));
            }
            state.conversation.conversation_id = Some(id);
        }
        None => match client.create_conversation("repl").await {
            Ok(id) => {
                state.register_initial_tab(id.clone(), "repl".to_owned());
                state.known_conversations.insert(
                    0,
                    ConversationSummary {
                        id: id.clone(),
                        name: "repl".to_owned(),
                    },
                );
                state.conversation.conversation_id = Some(id);
            }
            Err(err) => state.set_toast(format!("conversation error: {err}")),
        },
    }
    if let Ok(count) = client.compaction_status().await {
        state.conversation.compactions_applied = count;
    }
    if let Ok(jobs) = client.list_jobs(Some(16), false).await {
        state.jobs = jobs;
    }
}

/// Creates a brand-new conversation and opens it in a dedicated tab without
/// replacing or interrupting any existing tab.
pub(in crate::repl) async fn open_new_tab(client: &mut Option<ReplClient>, state: &mut ReplState) {
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    let limit = seeded_limit(state);
    match conn.create_conversation("repl").await {
        Ok(id) => {
            let short = id.get(..8).unwrap_or(&id).to_owned();
            let (idx, _) = state.open_or_focus_tab(id.clone(), "repl".to_owned(), limit);
            if !state.known_conversations.iter().any(|c| c.id == id) {
                state.known_conversations.insert(
                    0,
                    ConversationSummary {
                        id,
                        name: "repl".to_owned(),
                    },
                );
            }
            state.set_toast(format!("opened tab {} ({short})", idx.saturating_add(1)));
        }
        Err(err) => state.set_toast(err.to_string()),
    }
}

/// Opens or focuses a persisted conversation by exact ID or unique prefix,
/// restores its canonical history, and reattaches any in-flight host execution.
pub(in crate::repl) async fn open_conversation_by_id(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    target: &str,
) {
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    if let Ok(convs) = conn.list_conversations().await {
        state.known_conversations = convs;
    }
    let needle = target.trim();
    let matched = state
        .known_conversations
        .iter()
        .find(|c| c.id == needle)
        .or_else(|| {
            let mut prefixes = state
                .known_conversations
                .iter()
                .filter(|c| c.id.starts_with(needle));
            let first = prefixes.next()?;
            prefixes.next().is_none().then_some(first)
        })
        .cloned();
    let (conv_id, title) = match matched {
        Some(summary) => (summary.id, summary.name),
        None => (needle.to_owned(), "repl".to_owned()),
    };
    let short = conv_id.get(..8).unwrap_or(&conv_id).to_owned();
    let limit = seeded_limit(state);
    let prev_tab = state.active_tab;
    let (idx, created) = state.open_or_focus_tab(conv_id.clone(), title, limit);
    if created {
        if let Err(err) = conn.sync_conversation(state, &conv_id, true).await {
            let _ = state.close_tab(idx);
            let _ = state.switch_to_tab(prev_tab);
            state.set_toast(format!("could not load {short}: {err}"));
            return;
        }
        if let Ok(Some(exec_id)) = conn.active_execution(&conv_id).await {
            state.execution = Some(ActiveExecutionState::new(exec_id));
        }
    }
    state.set_toast(format!(
        "switched to tab {} ({short})",
        idx.saturating_add(1)
    ));
}
