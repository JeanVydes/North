//! Chronological tool, reasoning, and diff actions on [`ReplState`].

use super::{ActiveOverlay, ReplState, ToolCardState};

impl ReplState {
    /// Ensures a tool card exists in chronological order and updates its name
    /// if it previously held the placeholder `"tool"`.
    pub fn ensure_tool_card(&mut self, call_id: String, name: String) -> &mut ToolCardState {
        if !self.tool_order.iter().any(|id| id == &call_id) {
            self.tool_order.push(call_id.clone());
        }
        let card = self
            .tools
            .entry(call_id.clone())
            .or_insert_with(|| ToolCardState::new(call_id, name.clone()));
        if card.name == "tool" && name != "tool" {
            card.name = name;
        }
        card
    }

    /// Opens the diff overlay for a specific tool call ID if diff text exists.
    pub fn open_tool_diff(&mut self, call_id: &str) -> bool {
        let Some(card) = self.tools.get(call_id) else {
            return false;
        };
        let (Some(old_text), Some(new_text)) = (&card.old_text, &card.new_text) else {
            return false;
        };
        let title = if card.summary.is_empty() {
            card.name.clone()
        } else {
            card.summary.clone()
        };
        self.overlay = ActiveOverlay::Diff {
            title,
            old_text: old_text.clone(),
            new_text: new_text.clone(),
            split: false,
        };
        true
    }

    /// Toggles collapsed/expanded state on the latest reasoning block.
    pub fn toggle_latest_reasoning(&mut self) -> bool {
        if let Some(exec) = &mut self.execution
            && let Some(block) = exec.reasoning.last_mut()
        {
            block.expanded = !block.expanded;
            return true;
        }
        for entry in self.transcript.iter_mut().rev() {
            if let Some(block) = entry.reasoning.last_mut() {
                block.expanded = !block.expanded;
                return true;
            }
        }
        false
    }

    /// Toggles all reasoning blocks in the transcript and live execution.
    pub fn toggle_all_reasoning(&mut self) -> bool {
        let mut any_collapsed = false;
        let mut count = 0usize;
        if let Some(exec) = &self.execution {
            for b in &exec.reasoning {
                count = count.saturating_add(1);
                if !b.expanded {
                    any_collapsed = true;
                }
            }
        }
        for entry in &self.transcript {
            for b in &entry.reasoning {
                count = count.saturating_add(1);
                if !b.expanded {
                    any_collapsed = true;
                }
            }
        }
        if count == 0 {
            return false;
        }
        if let Some(exec) = &mut self.execution {
            for b in &mut exec.reasoning {
                b.expanded = any_collapsed;
            }
        }
        for entry in &mut self.transcript {
            for b in &mut entry.reasoning {
                b.expanded = any_collapsed;
            }
        }
        true
    }

    /// Toggles collapsed/expanded state on the chronologically latest tool card.
    pub fn toggle_latest_tool(&mut self) -> bool {
        if let Some(id) = self
            .tool_order
            .iter()
            .rev()
            .find(|id| self.tools.contains_key(id.as_str()))
            .cloned()
            && let Some(card) = self.tools.get_mut(&id)
        {
            card.expanded = !card.expanded;
            return true;
        }
        if let Some((_, card)) = self.tools.iter_mut().next_back() {
            card.expanded = !card.expanded;
            return true;
        }
        false
    }
}
