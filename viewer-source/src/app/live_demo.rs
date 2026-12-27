//! Opt-in demonstration bridge. Only the launching chat holds the inherited pipes.
//! It accepts typed design-view operations, not paths, UI scripts, or shell commands.
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    epoch: Option<u64>,
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    State,
    Pinout {
        part: String,
        #[serde(default)]
        offset: usize,
    },
    Net {
        name: String,
        #[serde(default)]
        offset: usize,
    },
    ShowPart {
        part: String,
    },
    ShowPin {
        part: String,
        pin: String,
    },
    FindPdf {
        text: String,
    },
}

struct Pending(Request, SyncSender<Value>);

pub(super) struct LiveDemo {
    incoming: Receiver<Pending>,
    enabled: bool,
    epoch: u64,
}

impl LiveDemo {
    fn start(ctx: &Context) -> Self {
        let (tx, incoming) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut output = std::io::stdout().lock();
            loop {
                let mut line = Vec::new();
                if input
                    .by_ref()
                    .take(4097)
                    .read_until(b'\n', &mut line)
                    .is_err()
                    || line.last() != Some(&b'\n')
                    || line.len() > 4096
                {
                    break;
                }
                let reply = match serde_json::from_slice::<Request>(&line) {
                    Ok(request) => {
                        let (answer, result) = mpsc::sync_channel(1);
                        if tx.send(Pending(request, answer)).is_err() {
                            break;
                        }
                        wake.request_repaint();
                        match result.recv() {
                            Ok(value) => value,
                            Err(_) => break,
                        }
                    }
                    Err(_) => json!({"ok":false,"error":"Invalid demo request"}),
                };
                if serde_json::to_writer(&mut output, &reply).is_err()
                    || output.write_all(b"\n").is_err()
                    || output.flush().is_err()
                {
                    break;
                }
            }
            wake.request_repaint();
        });
        Self {
            incoming,
            enabled: true,
            epoch: 1,
        }
    }

    pub(super) fn toggle(&mut self, ui: &mut Ui) {
        let label = if self.enabled {
            "Live Assist: ON"
        } else {
            "Live Assist: OFF"
        };
        if ui
            .selectable_label(self.enabled, label)
            .on_hover_text(
                "Allow this local demo session to inspect and navigate the active design",
            )
            .clicked()
        {
            self.enabled = !self.enabled;
            self.epoch += 1;
        }
    }
}

impl BoardViewerApp {
    pub fn start_live_demo(&mut self, ctx: &Context) {
        self.live_demo = Some(LiveDemo::start(ctx));
    }

    pub fn open_demo_pair(&mut self, ctx: &Context, board: &Path, pdf: &Path) {
        self.request_open(
            ctx,
            OpenFiles {
                board: Some(absolute(board)),
                pdf: Some(absolute(pdf)),
                history_paths: vec![],
            },
        );
    }

    pub(super) fn live_document_changed(&mut self) {
        if let Some(demo) = &mut self.live_demo {
            demo.epoch += 1;
        }
    }

    pub(super) fn poll_live_demo(&mut self, ctx: &Context) {
        let Some(demo) = &self.live_demo else {
            return;
        };
        let Pending(request, reply) = match demo.incoming.try_recv() {
            Ok(cmd) => cmd,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.live_demo = None;
                return;
            }
        };
        let epoch = demo.epoch;
        let result = if !demo.enabled {
            Err("Live Assist is OFF")
        } else if !matches!(request.command, Command::State) && request.epoch != Some(epoch) {
            Err("Design or permission changed; request state again")
        } else if self.pending_open.is_some()
            || self.replace_prompt.is_some()
            || self.dialog.is_some()
            || self.error.is_some()
            || self.updates.is_open()
        {
            Err("Viewer is busy or waiting for user input")
        } else {
            self.live_command(request.command)
        };
        let message = match result {
            Ok(value) => json!({"id":request.id,"epoch":epoch,"ok":true,"result":value}),
            Err(error) => json!({"id":request.id,"epoch":epoch,"ok":false,"error":error}),
        };
        let _ = reply.send(message);
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn live_command(&mut self, command: Command) -> Result<Value, &'static str> {
        let index = self
            .current
            .checked_sub(1)
            .ok_or("No active design; choose the document tab")?;
        let tab = self.tabs.get_mut(index).ok_or("No active design")?;
        if matches!(command, Command::State) {
            let viewer = tab.viewer();
            let data = tab.board().map(|t| {
                let board = &t.doc.board;
                let pin = t.canvas.selected_pin.and_then(|id|board.pins.get(id));
                json!({"file":file_name(&t.path),"parts":board.parts.len(),"pins":board.pins.len(),"nets":board.nets.len(),"part":t.canvas.selected_part,"pin":pin.map(|p|&p.pin_number),"net":t.canvas.selected_net,"side":t.canvas.current_layer.name(),"zoom_percent":t.canvas.zoom_percent(&t.doc)})
            });
            return Ok(
                json!({"view":if tab.shows_pdf(){"schematic"}else{"board"},"board":data,"pdf":viewer.path().map(file_name),"pdf_pages":viewer.page_count(),"pdf_search":viewer.live_search_state()}),
            );
        }
        if let Command::FindPdf { text } = command {
            let text = text.trim();
            if text.is_empty() || text.chars().count() > 100 || text.chars().any(char::is_control) {
                return Err("Invalid reference");
            }
            if !tab.viewer().has_document() {
                return Err("No schematic loaded");
            }
            if let Some(t) = tab.board_mut() {
                t.enter_schematic();
            }
            tab.viewer_mut().find_reference(text);
            self.status.info = format!("Live Assist · Searching schematic: {text}");
            return Ok(json!({"search_started":text}));
        }
        let t = tab.board_mut().ok_or("No BoardView loaded")?;
        let board = &t.doc.board;
        match command {
            Command::Pinout { part, offset } => {
                let name = resolve_name(board.parts.keys(), &part)
                    .ok_or("Part not found in this board")?;
                let part = &board.parts[&name];
                let rows: Vec<_> = part
                    .pins
                    .iter()
                    .skip(offset)
                    .take(32)
                    .map(|&id| {
                        let p = &board.pins[id];
                        json!({"pin":p.pin_number,"net":p.net_name,"side":p.layer.name()})
                    })
                    .collect();
                Ok(
                    json!({"part":name,"value":part.value,"type":part.part_type,"total":part.pins.len(),"offset":offset,"pins":rows}),
                )
            }
            Command::Net { name, offset } => {
                let name =
                    resolve_name(board.nets.keys(), &name).ok_or("Net not found in this board")?;
                let net = &board.nets[&name];
                let rows: Vec<_> = net
                    .pins
                    .iter()
                    .skip(offset)
                    .take(32)
                    .map(|&id| {
                        let p = &board.pins[id];
                        json!({"part":p.part_name,"pin":p.pin_number,"side":p.layer.name()})
                    })
                    .collect();
                Ok(json!({"net":name,"total":net.pins.len(),"offset":offset,"members":rows}))
            }
            Command::ShowPart { ref part } | Command::ShowPin { ref part, .. } => {
                let name =
                    resolve_name(board.parts.keys(), part).ok_or("Part not found in this board")?;
                let target = if let Command::ShowPin { pin, .. } = &command {
                    let mut ids =
                        board.parts[&name].pins.iter().copied().filter(|&id| {
                            board.pins[id].pin_number.eq_ignore_ascii_case(pin.trim())
                        });
                    let id = ids.next().ok_or("Pin not found on this part")?;
                    if ids.next().is_some() {
                        return Err("Pin label is ambiguous on this part");
                    }
                    Some(id)
                } else {
                    None
                };
                t.enter_board();
                t.apply_board_reset(&mut self.toolbar, &mut self.status);
                t.canvas.select_part_by_name(&t.doc, &name, true);
                t.canvas.focus_part(&t.doc, &name);
                if let Some(id) = target {
                    let side = t.doc.board.pins[id].layer;
                    if matches!(side, Layer::Top | Layer::Bottom) {
                        t.canvas.set_layer(side);
                    }
                    t.canvas.select_pin(&t.doc, id, true);
                }
                t.handle_canvas_events(&mut self.toolbar, &mut self.status);
                let pin = target.map(|id| &t.doc.board.pins[id]);
                self.status.info = format!(
                    "Live Assist · {}{}",
                    name,
                    pin.map_or(String::new(), |p| format!(
                        ".{} · {}",
                        p.pin_number, p.net_name
                    ))
                );
                Ok(
                    json!({"shown":name,"pin":pin.map(|p| &p.pin_number),"net":pin.map(|p| &p.net_name),"side":t.canvas.current_layer.name(),"zoom_percent":t.canvas.zoom_percent(&t.doc)}),
                )
            }
            Command::State | Command::FindPdf { .. } => Err("Unexpected view operation"),
        }
    }
}
