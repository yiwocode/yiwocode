//! Reconcile block-local assistant records with streamed text exactly once.
use super::*;

#[derive(Default)]
pub(super) struct Message {
    id: String,
    pub(super) text: Zeroizing<String>,
    ends: Vec<usize>,
    index: usize,
    offset: usize,
    block: Option<Block>,
    tool: bool,
    stopped: bool,
}
enum Block {
    Thinking,
    Text,
    Input(Zeroizing<String>),
    Confirmed,
}

impl Message {
    pub(super) fn thinking(&self) -> bool {
        matches!(self.block, Some(Block::Thinking))
    }
    pub(super) fn partial_text(&self) -> bool {
        matches!(self.block, Some(Block::Text)) && self.offset > self.start()
    }
    pub(super) fn rewind(&mut self) {
        self.block = None;
        self.index = 0;
        self.offset = 0;
    }
    fn start(&self) -> usize {
        self.ends
            .get(..self.index)
            .and_then(|e| e.last())
            .copied()
            .unwrap_or(0)
    }
    fn check(&self, v: &Value) -> Result<()> {
        if self.stopped || v["index"].as_u64() != Some(self.index as u64) {
            return Err(ClaudeError::Protocol);
        }
        Ok(())
    }
    fn delta(&mut self, delta: &Value, remaining: &mut usize) -> Result<Option<ClaudeEvent>> {
        match &mut self.block {
            Some(Block::Thinking)
                if delta["type"] == "thinking_delta" && delta["thinking"].is_string() =>
            {
                Ok(None)
            }
            // A provider can terminate a thinking block with an opaque signature.
            // It has no display or tool semantics. Never store or forward it.
            Some(Block::Thinking)
                if delta["type"] == "signature_delta" && delta["signature"].is_string() =>
            {
                Ok(None)
            }
            Some(Block::Text) if delta["type"] == "text_delta" => {
                let part = delta["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(ClaudeError::Protocol)?;
                let end = self.offset + part.len();
                if self.ends.get(self.index).is_some_and(|limit| end > *limit) {
                    return Err(ClaudeError::Protocol);
                }
                let old = self
                    .text
                    .get(self.offset..end.min(self.text.len()))
                    .ok_or(ClaudeError::Protocol)?;
                let suffix = part.strip_prefix(old).ok_or(ClaudeError::Protocol)?;
                self.offset = end;
                if suffix.is_empty() {
                    return Ok(None);
                }
                *remaining = remaining
                    .checked_sub(suffix.len())
                    .ok_or(ClaudeError::Limit)?;
                self.text.push_str(suffix);
                Ok(Some(ClaudeEvent::Stream(StreamEvent::Text(suffix.into()))))
            }
            Some(Block::Input(input)) if delta["type"] == "input_json_delta" => {
                let part = delta["partial_json"]
                    .as_str()
                    .ok_or(ClaudeError::Protocol)?;
                if input.len() + part.len() > MAX_TEXT {
                    return Err(ClaudeError::Limit);
                }
                input.push_str(part);
                Ok(None)
            }
            _ => Err(ClaudeError::Protocol),
        }
    }
    pub(super) fn confirm(
        &mut self,
        msg: &Value,
        tool: Option<&mut Tool>,
    ) -> Result<Option<ClaudeEvent>> {
        if msg["id"] != self.id
            || msg["role"] != "assistant"
            || !msg["stop_reason"].is_null()
            || !msg["stop_sequence"].is_null()
        {
            return Err(ClaudeError::Protocol);
        }
        let [block] = msg["content"]
            .as_array()
            .ok_or(ClaudeError::Protocol)?
            .as_slice()
        else {
            return Err(ClaudeError::Protocol);
        };
        match &self.block {
            Some(Block::Thinking)
                if block["type"] == "thinking" && block["thinking"].is_string() =>
            {
                // Private content never contributes to text or tool input.
            }
            Some(Block::Text) if block["type"] == "text" => {
                let text = self
                    .text
                    .get(self.start()..self.offset)
                    .ok_or(ClaudeError::Protocol)?;
                if text.is_empty()
                    || block["text"] != text
                    || self.ends.get(self.index).map_or(self.text.len(), |n| *n) != self.offset
                {
                    return Err(ClaudeError::Protocol);
                }
            }
            Some(Block::Input(input)) if block["type"] == "tool_use" => {
                let tool = tool.ok_or(ClaudeError::Protocol)?;
                tool.confirm(block, input)?;
            }
            _ => return Err(ClaudeError::Protocol),
        }
        self.block = Some(Block::Confirmed);
        Ok(None)
    }
}

impl Claude {
    pub(super) fn stream(&mut self, v: &Value) -> Result<Option<ClaudeEvent>> {
        let kind = identifier(&v["type"])?;
        if self.phase == Phase::Ready && kind == "message_start" {
            let msg = &v["message"];
            let id = identifier(&msg["id"])?;
            if msg["role"] != "assistant"
                || !msg["stop_reason"].is_null()
                || !msg["stop_sequence"].is_null()
                || !msg["content"].as_array().is_some_and(Vec::is_empty)
                || self.replay != (id == self.message.id)
            {
                return Err(ClaudeError::Protocol);
            }
            self.phase = Phase::Message;
            if self.replay {
                self.replay = false;
                return Ok(None);
            }
            if let Some(tool) = self.tool.take() {
                self.settled.push(tool);
            }
            self.message = Message {
                id: id.into(),
                ..Message::default()
            };
            return Ok(Some(ClaudeEvent::Stream(StreamEvent::MessageStarted)));
        }
        if self.phase != Phase::Message {
            return Err(ClaudeError::Protocol);
        }
        let msg = &mut self.message;
        match kind {
            "content_block_start" if msg.block.is_none() => {
                msg.check(v)?;
                if msg.index >= 128 {
                    return Err(ClaudeError::Limit);
                }
                let block = &v["content_block"];
                msg.block = Some(match block["type"].as_str() {
                    Some("thinking")
                        if block["thinking"] == ""
                            && msg.index == 0
                            && msg.text.is_empty()
                            && msg.ends.is_empty() =>
                    {
                        Block::Thinking
                    }
                    Some("text") if block["text"] == "" => Block::Text,
                    Some("tool_use") if msg.offset == msg.text.len() => {
                        if let Some(tool) = self.tool.take() {
                            self.waiting.push(tool);
                        }
                        let tool = Tool::new(block)?;
                        if tool.name == "StructuredOutput" && self.output.is_none() {
                            return Err(ClaudeError::Unsupported);
                        }
                        if self.waiting.len() + self.settled.len() >= 64 {
                            return Err(ClaudeError::Limit);
                        }
                        if self
                            .waiting
                            .iter()
                            .chain(&self.settled)
                            .any(|t| t.id == tool.id)
                        {
                            return Err(ClaudeError::Protocol);
                        }
                        self.tool = Some(tool);
                        msg.tool = true;
                        Block::Input(Zeroizing::default())
                    }
                    _ => return Err(ClaudeError::Unsupported),
                });
            }
            "content_block_delta" => {
                msg.check(v)?;
                return msg.delta(&v["delta"], &mut self.remaining);
            }
            "content_block_stop" if matches!(msg.block, Some(Block::Confirmed)) => {
                msg.check(v)?;
                if msg.index == msg.ends.len() {
                    msg.ends.push(msg.offset)
                }
                msg.index += 1;
                msg.block = None;
            }
            "message_delta"
                if !msg.stopped
                    && msg.block.is_none()
                    && (msg.tool || !msg.text.is_empty())
                    && msg.index > 0
                    && msg.index == msg.ends.len()
                    && msg.offset == msg.text.len()
                    && v["delta"]["stop_sequence"].is_null()
                    && v["delta"]["stop_reason"]
                        == if msg.tool { "tool_use" } else { "end_turn" } =>
            {
                msg.stopped = true;
            }
            "message_stop" if msg.stopped => {
                self.phase = if msg.tool {
                    Phase::Permission
                } else {
                    Phase::Result
                };
                return Ok(Some(ClaudeEvent::Stream(StreamEvent::MessageCompleted)));
            }
            _ => return Err(ClaudeError::Protocol),
        }
        Ok(None)
    }
}
