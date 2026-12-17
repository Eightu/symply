#![windows_subsystem = "windows"]

use eframe::egui::{self, Align2, Color32, FontId, Rect, Shape, Stroke, pos2, vec2};
use std::time::{Duration, Instant};
use symply_sim::{Dashboard, HEIGHT, WIDTH};

struct App {
    model: Dashboard,
    deadline: Instant,
}

fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let (point, pressed, down) = ui.ctx().input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        if let Some(pos) = point {
            if pressed {
                let was_paused = self.model.paused;
                self.model.press(pos.x, pos.y);
                if was_paused && !self.model.paused {
                    self.deadline = now + Duration::from_secs(1);
                }
            } else if down {
                self.model.motion(pos.y);
            }
        }
        if !down {
            self.model.release();
        }
        if !self.model.paused {
            if now >= self.deadline {
                self.model.next();
                self.deadline = now + Duration::from_secs(1);
            }
            ui.ctx().request_repaint_after(self.deadline - now);
        }

        let scene = self.model.scene();
        let p = ui.painter();
        let tile = |item: &symply_sim::Tile| {
            let [x, y, w, h] = item.box_xywh;
            p.rect_filled(
                Rect::from_min_size(pos2(x, y), vec2(w, h)),
                item.r,
                rgb(item.color),
            );
        };
        scene.tiles.iter().for_each(tile);
        for line in scene.lines {
            p.add(Shape::line(
                line.points.into_iter().map(|[x, y]| pos2(x, y)).collect(),
                Stroke::new(line.width, rgb(line.color)),
            ));
        }
        scene.dots.iter().for_each(tile);
        for label in scene.labels {
            p.text(
                pos2(label.p[0], label.p[1]),
                Align2::LEFT_CENTER,
                label.value,
                FontId::proportional(label.size),
                rgb(label.color),
            );
        }
    }
}

fn main() -> eframe::Result {
    let size = [WIDTH as f32, HEIGHT as f32];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_resizable(false),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Symply  /  egui",
        options,
        Box::new(|_| {
            Ok(Box::new(App {
                model: Dashboard::from_args(),
                deadline: Instant::now() + Duration::from_secs(1),
            }))
        }),
    )
}
