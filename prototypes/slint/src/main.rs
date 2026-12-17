#![windows_subsystem = "windows"]

use slint::{Color, ComponentHandle, ModelRc, VecModel};
use std::{cell::RefCell, fmt::Write, rc::Rc, time::Duration};
use symply_sim::{Dashboard, Tile};

slint::slint! {
    #[edition = "1.19"]
    export struct Block {
        left: float, top: float, w: float, h: float, radius: float, ink: color,
    }
    export struct Trace { data: string, thickness: float, ink: color }
    export struct Caption { left:float, cy:float, value:string, size:float, ink:color }
    component Panel inherits Rectangle {
        in property <Block> b;
        x: b.left * 1px;
        y: b.top * 1px;
        width: b.w * 1px;
        height: b.h * 1px;
        border-radius: b.radius * 1px;
        background: b.ink;
    }
    export component Study inherits Window {
        title: "Symply  /  Slint";
        width: 1000px;
        height: 676px;
        background: #101419;
        in property <[Block]> tiles;
        in property <[Trace]> lines;
        in property <[Block]> dots;
        in property <[Caption]> labels;
        callback pointer(int,float,float);
        for tile in root.tiles : Panel { b: tile; }
        for trace in root.lines : Path {
            x: 0px; y: 0px; width: 1000px; height: 676px;
            viewbox-width: 1000; viewbox-height: 676;
            stroke: trace.ink;
            stroke-width: trace.thickness * 1px;
            stroke-line-join: round;
            commands: trace.data;
        }
        for tile in root.dots : Panel { b: tile; }
        for item in root.labels : Text {
            x: item.left * 1px; y: (item.cy - item.size) * 1px;
            height: item.size * 2px;
            width: root.width - self.x;
            font-family: "Segoe UI";
            font-size: item.size * 1px;
            vertical-alignment: center;
            text: item.value;
            color: item.ink;
        }
        TouchArea {
            pointer-event(e) => {
                if (e.button == PointerEventButton.left) {
                    if (e.kind == PointerEventKind.down) {
                        root.pointer(0,self.mouse-x / 1px,self.mouse-y / 1px);
                    } else if (e.kind == PointerEventKind.up) {
                        root.pointer(2,0,0);
                    }
                }
            }
            moved => {
                if (self.pressed) {root.pointer(1,0,self.mouse-y / 1px);}
            }
        }
    }
}

fn model<T: 'static + Clone>(data: impl Iterator<Item = T>) -> ModelRc<T> {
    Rc::new(VecModel::from(data.collect::<Vec<_>>())).into()
}
fn rgb(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
fn block(tile: Tile) -> Block {
    let [left, top, w, h] = tile.box_xywh;
    Block {
        left,
        top,
        w,
        h,
        radius: tile.r,
        ink: rgb(tile.color),
    }
}

fn render(app: &Study, state: &Dashboard) {
    let s = state.scene();
    app.set_tiles(model(s.tiles.into_iter().map(block)));
    app.set_dots(model(s.dots.into_iter().map(block)));
    app.set_lines(model(s.lines.into_iter().map(|line| {
        let mut data = String::new();
        for (i, [x, y]) in line.points.into_iter().enumerate() {
            let cmd = if i == 0 { 'M' } else { 'L' };
            write!(data, "{cmd}{x:.2} {y:.2} ").unwrap();
        }
        Trace {
            data: data.into(),
            thickness: line.width,
            ink: rgb(line.color),
        }
    })));
    app.set_labels(model(s.labels.into_iter().map(|t| Caption {
        left: t.p[0],
        cy: t.p[1],
        value: t.value.into(),
        size: t.size,
        ink: rgb(t.color),
    })));
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = Study::new()?;
    let state = Rc::new(RefCell::new(Dashboard::from_args()));
    render(&ui, &state.borrow());
    let timer = Rc::new(slint::Timer::default());
    let w = ui.as_weak();
    let m = state.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            if let Some(ui) = w.upgrade() {
                let mut sim = m.borrow_mut();
                sim.next();
                render(&ui, &sim);
            }
        },
    );
    if state.borrow().paused {
        timer.stop();
    }
    let w = ui.as_weak();
    ui.on_pointer(move |kind, x, y| {
        let Some(ui) = w.upgrade() else { return };
        let mut sim = state.borrow_mut();
        match kind {
            0 => {
                let paused = sim.paused;
                sim.press(x, y);
                if paused != sim.paused {
                    if sim.paused {
                        timer.stop();
                    } else {
                        timer.restart();
                    }
                }
            }
            1 => {
                if !sim.motion(y) {
                    return;
                }
            }
            _ => {
                sim.release();
                return;
            }
        }
        render(&ui, &sim);
    });
    ui.run()
}
