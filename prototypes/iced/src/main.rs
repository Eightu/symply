#![windows_subsystem = "windows"]

use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::{
    Color, Element, Fill, Font, Point, Rectangle, Renderer, Size, Subscription, Theme, alignment,
    mouse,
};
use std::time::Duration;
use symply_sim::{Dashboard, HEIGHT, WIDTH};

struct App(Dashboard);

#[derive(Debug, Clone)]
enum Msg {
    Tick,
    Press(Point),
    Drag(f32),
    Release,
}

fn rgb(c: u32) -> Color {
    Color::from_rgb8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn clock() -> impl iced::futures::Stream<Item = Msg> {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if tx.unbounded_send(Msg::Tick).is_err() {
                break;
            }
        }
    });
    rx
}

impl App {
    fn update(&mut self, msg: Msg) {
        match msg {
            Msg::Tick => self.0.next(),
            Msg::Press(p) => self.0.press(p.x, p.y),
            Msg::Drag(y) => {
                self.0.motion(y);
            }
            Msg::Release => self.0.release(),
        }
    }
    fn subscription(&self) -> Subscription<Msg> {
        if self.0.paused {
            Subscription::none()
        } else {
            Subscription::run(clock)
        }
    }
    fn view(&self) -> Element<'_, Msg> {
        iced::widget::canvas(self).width(Fill).height(Fill).into()
    }
}

impl canvas::Program<Msg> for App {
    type State = bool;
    fn update(
        &self,
        down: &mut bool,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Msg>> {
        use mouse::Event::*;
        let canvas::Event::Mouse(ev) = event else {
            return None;
        };
        let msg = match ev {
            ButtonPressed(mouse::Button::Left) => {
                *down = true;
                Msg::Press(cursor.position_in(bounds)?)
            }
            ButtonReleased(mouse::Button::Left) => {
                *down = false;
                Msg::Release
            }
            CursorMoved { .. } if *down => Msg::Drag(cursor.position_in(bounds)?.y),
            _ => return None,
        };
        Some(canvas::Action::publish(msg))
    }

    fn draw(
        &self,
        _: &bool,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let scene = self.0.scene();
        let tile = |f: &mut Frame, item: symply_sim::Tile| {
            let [x, y, w, h] = item.box_xywh;
            f.fill(
                &Path::rounded_rectangle(Point::new(x, y), Size::new(w, h), item.r.into()),
                rgb(item.color),
            );
        };
        for t in scene.tiles {
            tile(&mut f, t);
        }
        for line in scene.lines {
            let path = Path::new(|b| {
                b.move_to(Point::from(line.points[0]));
                for p in &line.points[1..] {
                    b.line_to(Point::from(*p));
                }
            });
            f.stroke(
                &path,
                Stroke::default()
                    .with_width(line.width)
                    .with_color(rgb(line.color)),
            );
        }
        for t in scene.dots {
            tile(&mut f, t);
        }
        for label in scene.labels {
            f.fill_text(canvas::Text {
                content: label.value,
                position: Point::from(label.p),
                size: label.size.into(),
                font: Font::with_name("Segoe UI"),
                align_y: alignment::Vertical::Center,
                color: rgb(label.color),
                ..Default::default()
            });
        }
        vec![f.into_geometry()]
    }
}

fn main() -> iced::Result {
    iced::application(|| App(Dashboard::from_args()), App::update, App::view)
        .subscription(App::subscription)
        .title("Symply  /  Iced")
        .window_size(Size::new(WIDTH as f32, HEIGHT as f32))
        .resizable(false)
        .centered()
        .run()
}
