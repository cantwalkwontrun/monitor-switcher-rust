//! A tiny code-drawn footer hippo. No assets, threads or background timers.
use crate::hippo_antics::{Antic, Antics, Playing};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::time::{Duration, Instant};

const FRAME_INTERVAL: Duration = Duration::from_millis(100);
const SCALE: f32 = 2.0;
const SPRITE_HEIGHT: f32 = 26.0;
pub(crate) const FOOTER_LANE_HEIGHT: u32 = 72;
const SPRITE_WIDTH: f32 = 38.0;
const SPRITE_SIZE: Vec2 = Vec2::new(SPRITE_WIDTH * SCALE, SPRITE_HEIGHT * SCALE);
const HIPPO_OUTLINE: Color32 = Color32::from_rgb(60, 60, 86);
pub(crate) const HIPPO_BODY: Color32 = Color32::from_rgb(155, 162, 187);
const REACTION_DURATION: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    #[default]
    Content,
    Curious,
    Thinking,
    Happy,
    Worried,
    Surprised,
    Dazed,
}

#[derive(Default)]
pub struct Runner {
    phase: f32,
    last_time: Option<f64>,
    sleeping: bool,
    reaction: Option<(Mood, Instant)>,
    antics: Antics,
}

impl Runner {
    pub fn pause_for_display_sleep(&mut self) {
        self.sleeping = true;
        self.last_time = None;
        self.antics.cancel();
    }

    pub fn react(&mut self, mood: Mood) {
        self.reaction = Some((mood, Instant::now() + REACTION_DURATION));
    }

    fn mood_at(&mut self, context: Mood, now: Instant) -> Mood {
        self.reaction = self.reaction.filter(|(_, deadline)| now < *deadline);
        if self.sleeping {
            Mood::Surprised
        } else if context != Mood::Content {
            context
        } else {
            self.reaction.map_or(Mood::Content, |(mood, _)| mood)
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, context: Mood) {
        let (time, visible, input) = ui.input(|input| {
            (
                input.time,
                input.viewport().visible() != Some(false),
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::PointerMoved(_)
                            | egui::Event::PointerButton { pressed: true, .. }
                            | egui::Event::Key { pressed: true, .. }
                            | egui::Event::MouseWheel { .. }
                    )
                }),
            )
        });
        if input {
            self.sleeping = false;
        }
        let mood = self.mood_at(context, Instant::now());
        let (lane, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), FOOTER_LANE_HEIGHT as f32),
            egui::Sense::hover(),
        );
        // Keep text padding, but let the hippo reach the actual footer edges.
        let lane = Rect::from_min_max(
            Pos2::new((lane.left() - 16.0).max(ui.clip_rect().left()), lane.top()),
            Pos2::new(
                (lane.right() + 16.0).min(ui.clip_rect().right()),
                lane.bottom(),
            ),
        );
        if !visible || !ui.is_rect_visible(lane) {
            self.last_time = None;
            return;
        }
        let elapsed = self
            .last_time
            .map_or(0.0, |last| (time - last).clamp(0.0, 0.2) as f32);
        self.last_time = Some(time);
        let travel = (lane.width() - SPRITE_SIZE.x).max(0.0);
        let old_direction = self.phase < 1.0;
        if !matches!(mood, Mood::Surprised | Mood::Thinking | Mood::Worried)
            && self.antics.moving()
            && travel > 0.0
        {
            let speed = if self
                .antics
                .playing
                .is_some_and(|active| matches!(active.kind, Antic::Fire | Antic::SmokeFire))
            {
                56.0
            } else {
                32.0
            };
            self.phase = (self.phase + elapsed * speed / travel).rem_euclid(2.0);
        }
        let facing_right = self.phase < 1.0;
        self.antics.advance(
            elapsed,
            mood == Mood::Content,
            old_direction != facing_right,
        );
        let fraction = if facing_right {
            self.phase
        } else {
            2.0 - self.phase
        };
        let origin = egui::pos2(
            lane.left() + fraction * travel,
            lane.bottom() - SPRITE_SIZE.y,
        );
        let palette = crate::theme::Palette::new(ui.visuals().dark_mode);
        let painter = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
        let stride = (time * 8.0) as u64 % 2 == 0;
        draw_scene(
            &painter,
            origin,
            facing_right,
            stride,
            mood,
            self.antics.playing,
            palette,
        );
        if !self.sleeping && mood != Mood::Surprised {
            // egui subtracts the predicted rendering time from delayed repaints.
            let render_time = ui.input(|input| input.predicted_dt.max(0.0));
            ui.ctx()
                .request_repaint_after(FRAME_INTERVAL + Duration::from_secs_f32(render_time));
        }
    }
}

fn draw_scene(
    painter: &egui::Painter,
    mut origin: Pos2,
    mut facing_right: bool,
    mut stride: bool,
    mut mood: Mood,
    playing: Option<Playing>,
    palette: crate::theme::Palette,
) {
    let mut jaw = 0;
    let mut roll = 1.0;
    if let Some(active) = playing {
        let progress = active.progress();
        match active.kind {
            Antic::Jump => {
                origin.y -= SCALE * 8.0 * 4.0 * progress * (1.0 - progress);
                mood = Mood::Happy;
            }
            Antic::Graze => {
                origin.y += if (active.elapsed * 5.0) as u32 % 2 == 0 {
                    2.0
                } else {
                    0.0
                };
                stride = false;
            }
            Antic::Bump => {
                facing_right = !facing_right;
                origin.x += (active.elapsed * 30.0).sin();
                mood = Mood::Surprised;
            }
            Antic::Fire | Antic::SmokeFire => mood = Mood::Surprised,
            Antic::Inject => {
                mood = if spoon_visible(active.elapsed) {
                    Mood::Curious
                } else {
                    Mood::Surprised
                };
                stride = false;
            }
            Antic::Drugged => {
                roll = tumble_roll(active.elapsed);
                origin.x += 6.0
                    * (active.elapsed / 0.75).clamp(0.0, 1.0)
                    * if facing_right { -1.0 } else { 1.0 };
                mood = if roll >= 0.0 {
                    Mood::Happy
                } else {
                    Mood::Dazed
                };
                stride = false;
            }
            Antic::Smoke | Antic::Poop => stride = false,
            Antic::Yawn => {
                jaw = yawn_opening(progress);
                mood = Mood::Curious;
                stride = false;
            }
        }
    }
    origin = origin.round();
    if roll != 1.0 {
        draw_hippo_turned(
            painter,
            origin,
            facing_right,
            stride,
            mood,
            palette,
            jaw,
            roll,
        );
    } else if jaw == 0 {
        draw_hippo(painter, origin, facing_right, stride, mood, palette);
    } else {
        draw_hippo_pose(painter, origin, facing_right, stride, mood, palette, jaw);
    }
    if let Some(active) = playing {
        draw_props(painter, origin, facing_right, active, palette);
    }
}

fn spoon_visible(elapsed: f32) -> bool {
    elapsed < 1.65
}

fn tumble_roll(elapsed: f32) -> f32 {
    let falling = (elapsed / 0.75).clamp(0.0, 1.0);
    let recovering = ((elapsed - 4.25) / 0.75).clamp(0.0, 1.0);
    1.0 - 2.0 * falling + 2.0 * recovering
}

fn yawn_opening(progress: f32) -> u8 {
    let open = (progress / 0.32).min((1.0 - progress) / 0.30);
    (open.clamp(0.0, 1.0) * 9.0).round() as u8
}

fn draw_props(
    painter: &egui::Painter,
    origin: Pos2,
    facing_right: bool,
    active: Playing,
    palette: crate::theme::Palette,
) {
    let pixel = |x: f32, y: f32, width: f32, height: f32, colour: Color32| {
        let x = if facing_right {
            x
        } else {
            SPRITE_WIDTH - x - width
        };
        painter.rect_filled(
            Rect::from_min_size(
                origin + Vec2::new(x * SCALE, y * SCALE),
                Vec2::new(width * SCALE, height * SCALE),
            ),
            0.0,
            colour,
        );
    };
    let beat = (active.elapsed * 10.0) as u32;
    match active.kind {
        Antic::Yawn => {} // The yawn is part of the hippo pose.
        Antic::Jump => {
            for x in [6.0, 22.0] {
                pixel(
                    x,
                    24.0 + 8.0 * 4.0 * active.progress() * (1.0 - active.progress()),
                    3.0,
                    1.0,
                    palette.muted,
                );
            }
        }
        Antic::Graze => {
            let green = Color32::from_rgb(82, 153, 73);
            for x in [31.0, 34.0, 37.0] {
                pixel(x, 21.0, 1.0, 3.0, green);
                pixel(x - 1.0, 20.0, 1.0, 1.0, green);
            }
            pixel(
                33.0,
                if beat % 2 == 0 { 17.0 } else { 18.0 },
                3.0,
                1.0,
                green,
            );
        }
        Antic::Smoke => {
            pixel(34.0, 15.0, 4.0, 1.0, Color32::from_gray(224));
            pixel(38.0, 15.0, 1.0, 1.0, Color32::from_rgb(236, 111, 57));
            for index in 0..3 {
                let rise = ((beat + index * 3) % 10) as f32;
                pixel(36.0 - index as f32, 12.0 - rise, 2.0, 2.0, palette.muted);
            }
        }
        Antic::Inject if spoon_visible(active.elapsed) => {
            let steel = Color32::from_rgb(225, 234, 247);
            // The handle crosses the near front foot; the foot grips over it.
            pixel(25.0, 20.0, 8.0, 2.0, HIPPO_OUTLINE);
            pixel(26.0, 20.0, 7.0, 1.0, steel);
            pixel(31.0, 17.0, 7.0, 4.0, HIPPO_OUTLINE);
            pixel(32.0, 18.0, 5.0, 2.0, steel);
            pixel(33.0, 19.0, 3.0, 1.0, Color32::from_rgb(112, 132, 164));
            pixel(27.0, 19.0, 2.0, 3.0, HIPPO_BODY);
            pixel(35.0, 23.0, 3.0, 3.0, Color32::from_rgb(204, 66, 81));
            pixel(35.0, 22.0, 3.0, 1.0, steel);
            let flame_top = if beat.is_multiple_of(2) { 20.0 } else { 21.0 };
            pixel(
                36.0,
                flame_top,
                1.0,
                22.0 - flame_top,
                Color32::from_rgb(255, 153, 60),
            );
        }
        Antic::Inject => {
            let steel = Color32::from_rgb(225, 234, 247);
            let brown = Color32::from_rgb(149, 89, 50);
            let flick = if active.elapsed < 2.1 { 2.0 } else { 0.0 };
            pixel(21.0 + flick, 17.0, 5.0, 1.0, Color32::BLACK);
            pixel(22.0 + flick, 16.0, 3.0, 1.0, steel);
            pixel(25.0 + flick, 14.0, 8.0, 7.0, Color32::BLACK);
            pixel(26.0 + flick, 15.0, 6.0, 5.0, brown);
            pixel(
                26.0 + flick,
                15.0,
                6.0,
                1.0,
                Color32::from_rgb(210, 156, 106),
            );
            pixel(33.0 + flick, 17.0, 3.0, 1.0, Color32::BLACK);
            pixel(35.0 + flick, 15.0, 1.0, 5.0, steel);
        }
        Antic::Drugged | Antic::Bump => {
            let colours = [
                palette.warning,
                palette.accent,
                Color32::from_rgb(223, 129, 190),
            ];
            for (index, colour) in colours.into_iter().enumerate() {
                let x = 12.0 + ((beat + index as u32 * 7) % 16) as f32;
                pixel(x, if index % 2 == 0 { 0.0 } else { -3.0 }, 2.0, 1.0, colour);
                pixel(
                    x + 1.0,
                    if index % 2 == 0 { -1.0 } else { -4.0 },
                    1.0,
                    3.0,
                    colour,
                );
            }
        }
        Antic::Fire | Antic::SmokeFire => {
            for index in 0..5 {
                let height = 5.0 + ((beat + index * 2) % 6) as f32;
                let x = 5.0 + index as f32 * 4.0;
                pixel(
                    x,
                    12.0 - height,
                    3.0,
                    height,
                    Color32::from_rgb(241, 114, 39),
                );
                pixel(
                    x + 1.0,
                    12.0 - height / 2.0,
                    1.0,
                    height / 2.0,
                    Color32::from_rgb(255, 219, 87),
                );
            }
        }
        Antic::Poop => {
            for index in 0..5 {
                let t = (active.progress() * 1.7 - index as f32 * 0.12).clamp(0.0, 1.0);
                if t > 0.0 && t < 1.0 {
                    pixel(
                        -2.0 - 17.0 * t,
                        15.0 - 18.0 * t * (1.0 - t) + 8.0 * t,
                        2.0,
                        2.0,
                        Color32::from_rgb(133, 91, 59),
                    );
                }
            }
        }
    }
}

fn draw_hippo(
    painter: &egui::Painter,
    origin: Pos2,
    facing_right: bool,
    stride: bool,
    mood: Mood,
    palette: crate::theme::Palette,
) {
    draw_hippo_pose(painter, origin, facing_right, stride, mood, palette, 0);
}

fn draw_hippo_pose(
    painter: &egui::Painter,
    origin: Pos2,
    facing_right: bool,
    stride: bool,
    mood: Mood,
    palette: crate::theme::Palette,
    jaw: u8,
) {
    draw_hippo_turned(
        painter,
        origin,
        facing_right,
        stride,
        mood,
        palette,
        jaw,
        1.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_hippo_turned(
    painter: &egui::Painter,
    origin: Pos2,
    facing_right: bool,
    stride: bool,
    mood: Mood,
    palette: crate::theme::Palette,
    jaw: u8,
    roll: f32,
) {
    let pixel = |x: f32, y: f32, width: f32, height: f32, colour: Color32| {
        let upright = roll >= 0.0;
        let x = if facing_right == upright {
            x
        } else {
            SPRITE_WIDTH - x - width
        };
        let stretch = roll.abs().max(0.30);
        let y = if upright {
            y
        } else {
            SPRITE_HEIGHT - y - height
        };
        let top = ((SPRITE_HEIGHT + (y - SPRITE_HEIGHT) * stretch) * SCALE).round();
        let bottom = ((SPRITE_HEIGHT + (y + height - SPRITE_HEIGHT) * stretch) * SCALE).round();
        painter.rect_filled(
            Rect::from_min_size(
                origin + Vec2::new(x * SCALE, top),
                Vec2::new(width * SCALE, (bottom - top).max(1.0)),
            ),
            0.0,
            colour,
        );
    };
    let shade = Color32::from_rgb(126, 133, 160);
    let highlight = Color32::from_rgb(177, 185, 203);
    let muzzle = Color32::from_rgb(191, 176, 194);
    let pink = Color32::from_rgb(207, 147, 163);
    let on_back = roll < 0.0;
    let standing =
        on_back || jaw > 0 || matches!(mood, Mood::Thinking | Mood::Worried | Mood::Surprised);
    let swing = if standing {
        0.0
    } else if stride {
        1.0
    } else {
        -1.0
    };

    // The far legs go behind the silhouette, so the belly naturally hides
    // their upper ends. The near pair is painted over the belly below.
    for x in [4.0 + swing, 21.0 - swing] {
        pixel(x, 17.0, 4.0, 7.0, HIPPO_OUTLINE);
        pixel(x + 1.0, 17.0, 2.0, 6.0, HIPPO_BODY);
    }
    for (x, y, w, h) in [
        (1.0, 12.0, 4.0, 2.0),
        (1.0, 13.0, 2.0, 3.0), // short tail
        (3.0, 11.0, 4.0, 7.0),
        (4.0, 9.0, 5.0, 11.0),
        (6.0, 7.0, 16.0, 14.0),
        (9.0, 6.0, 10.0, 16.0),
        (18.0, 8.0, 8.0, 13.0),
        (22.0, 7.0, 7.0, 13.0), // neck
        (24.0, 5.0, 9.0, 11.0),
        (26.0, 3.0, 3.0, 4.0), // rounded ear
        (30.0, 4.0, 2.0, 3.0),
    ] {
        if on_back && x >= 24.0 {
            continue;
        }
        pixel(x, y, w, h, HIPPO_OUTLINE);
    }
    for (x, y, w, h) in [
        (4.0, 12.0, 3.0, 5.0),
        (5.0, 10.0, 4.0, 9.0),
        (7.0, 8.0, 14.0, 12.0),
        (10.0, 7.0, 8.0, 14.0),
        (19.0, 9.0, 6.0, 11.0),
        (23.0, 8.0, 5.0, 11.0),
        (25.0, 6.0, 7.0, 9.0),
        (27.0, 4.0, 1.0, 2.0),
    ] {
        if on_back && x >= 24.0 {
            continue;
        }
        pixel(x, y, w, h, HIPPO_BODY);
    }
    pixel(7.0, 18.0, 2.0, 2.0, shade);
    pixel(9.0, 19.0, 14.0, 1.0, shade);
    pixel(11.0, 8.0, 6.0, 1.0, highlight);
    if !on_back {
        pixel(27.0, 4.0, 1.0, 1.0, pink);
    }

    for (x, joint, sides) in [(9.0 + swing, 18.0, 21.0), (26.0 - swing, 17.0, 20.0)] {
        // Start the outline below the joint. Extend the uninterrupted fill
        // upwards through the belly contour so there's no crosswise seam.
        pixel(x, sides, 4.0, 25.0 - sides, HIPPO_OUTLINE);
        pixel(x + 1.0, joint, 2.0, 24.0 - joint, HIPPO_BODY);
    }

    if on_back {
        // Bent neck: end at the front feet's level, not dangling beside the belly.
        pixel(24.0, 12.0, 8.0, 9.0, HIPPO_OUTLINE);
        pixel(26.0, 13.0, 6.0, 7.0, HIPPO_BODY);
        pixel(29.0, 13.0, 8.0, 12.0, HIPPO_OUTLINE);
        pixel(30.0, 14.0, 6.0, 10.0, muzzle);
        pixel(31.0, 21.0, 4.0, 1.0, HIPPO_OUTLINE);
        pixel(31.0, 20.0, 1.0, 1.0, HIPPO_OUTLINE);
        pixel(34.0, 20.0, 1.0, 1.0, HIPPO_OUTLINE);
        pixel(30.0, 18.0, 2.0, 1.0, pink);
        pixel(34.0, 18.0, 2.0, 1.0, pink);
        pixel(31.0, 15.0, 5.0, 3.0, HIPPO_OUTLINE);
        pixel(32.0, 17.0, 3.0, 1.0, highlight);
        return;
    }

    if jaw > 0 {
        let top = 13.0 - f32::from(jaw);
        let mouth = Color32::from_rgb(93, 44, 61);
        let tongue = Color32::from_rgb(193, 102, 125);
        let ivory = Color32::from_rgb(255, 237, 182);
        pixel(27.0, top + 3.0, 10.0, 17.0 - top, HIPPO_OUTLINE);
        pixel(28.0, top + 4.0, 8.0, 15.0 - top, mouth);
        pixel(30.0, 16.0, 5.0, 2.0, tongue);
        pixel(29.0, 18.0, 8.0, 3.0, HIPPO_OUTLINE);
        pixel(30.0, 19.0, 6.0, 1.0, muzzle);
        pixel(28.0, top, 8.0, 5.0, HIPPO_OUTLINE);
        pixel(29.0, top + 1.0, 6.0, 3.0, muzzle);
        pixel(33.0, top + 2.0, 1.0, 1.0, HIPPO_OUTLINE);
        pixel(29.0, top + 4.0, 2.0, 2.0, ivory);
        pixel(33.0, top + 4.0, 2.0, 2.0, ivory);
        pixel(30.0, 15.0, 2.0, 3.0, ivory);
        pixel(34.0, 14.0, 2.0, 4.0, ivory);
        pixel(25.0, 8.0, 2.0, 1.0, HIPPO_OUTLINE);
        return;
    }

    // Distinct blunt muzzle and cheek, extending beyond the forehead.
    pixel(29.0, 9.0, 8.0, 8.0, HIPPO_OUTLINE);
    pixel(27.0, 11.0, 9.0, 7.0, HIPPO_OUTLINE);
    pixel(36.0, 10.0, 2.0, 5.0, HIPPO_OUTLINE);
    pixel(30.0, 10.0, 6.0, 6.0, muzzle);
    pixel(28.0, 12.0, 7.0, 5.0, muzzle);
    pixel(36.0, 11.0, 1.0, 3.0, muzzle);
    pixel(33.0, 11.0, 1.0, 1.0, HIPPO_OUTLINE);
    pixel(35.0, 12.0, 1.0, 1.0, HIPPO_OUTLINE);
    pixel(29.0, 12.0, 1.0, 2.0, pink);
    match mood {
        Mood::Surprised => {
            pixel(26.0, 7.0, 3.0, 3.0, highlight);
            pixel(27.0, 8.0, 1.0, 2.0, HIPPO_OUTLINE);
            pixel(31.0, 14.0, 3.0, 2.0, HIPPO_OUTLINE);
            pixel(35.0, 1.0, 1.0, 4.0, palette.warning);
            pixel(35.0, 6.0, 1.0, 1.0, palette.warning);
        }
        Mood::Happy => {
            pixel(26.0, 7.0, 3.0, 1.0, HIPPO_OUTLINE);
            pixel(26.0, 8.0, 1.0, 1.0, HIPPO_OUTLINE);
            pixel(28.0, 8.0, 1.0, 1.0, HIPPO_OUTLINE);
            pixel(30.0, 14.0, 5.0, 1.0, HIPPO_OUTLINE);
            pixel(31.0, 15.0, 3.0, 1.0, pink);
        }
        Mood::Worried => {
            pixel(26.0, 6.0, 1.0, 1.0, HIPPO_OUTLINE);
            pixel(27.0, 7.0, 2.0, 1.0, HIPPO_OUTLINE);
            pixel(27.0, 9.0, 1.0, 1.0, HIPPO_OUTLINE);
            pixel(31.0, 14.0, 3.0, 1.0, HIPPO_OUTLINE);
            pixel(30.0, 15.0, 1.0, 1.0, HIPPO_OUTLINE);
        }
        Mood::Thinking => {
            pixel(26.0, 8.0, 3.0, 1.0, HIPPO_OUTLINE);
            pixel(32.0, 15.0, 3.0, 1.0, HIPPO_OUTLINE);
            for (x, y) in [(32.0, 5.0), (34.0, 3.0), (36.0, 1.0)] {
                pixel(x, y, 1.0, 1.0, palette.accent);
            }
        }
        Mood::Dazed => {
            pixel(26.0, 7.0, 3.0, 1.0, HIPPO_OUTLINE);
            pixel(27.0, 9.0, 1.0, 1.0, HIPPO_OUTLINE);
            pixel(31.0, 14.0, 2.0, 1.0, HIPPO_OUTLINE);
            pixel(33.0, 15.0, 2.0, 1.0, HIPPO_OUTLINE);
        }
        Mood::Content | Mood::Curious => {
            pixel(27.0, 7.0, 1.0, 2.0, HIPPO_OUTLINE);
            if mood == Mood::Curious {
                pixel(26.0, 6.0, 2.0, 1.0, HIPPO_OUTLINE);
            } else {
                pixel(29.0, 14.0, 1.0, 1.0, HIPPO_OUTLINE);
            }
            pixel(30.0, 15.0, 6.0, 1.0, HIPPO_OUTLINE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(runner: &mut Runner, time: f64, hidden: bool, surprised: bool) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 80.0))),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .occluded = Some(hidden);
        ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                runner.show(
                    ui,
                    if surprised {
                        Mood::Surprised
                    } else {
                        Mood::Content
                    },
                );
            });
        })
    }

    #[test]
    fn runner_moves_only_while_visible_and_freezes_for_the_sleep_countdown() {
        let mut runner = Runner::default();
        draw(&mut runner, 0.0, false, false).drop_without_applying_deltas();
        draw(&mut runner, 0.1, false, false).drop_without_applying_deltas();
        assert!(runner.phase > 0.0);
        let before = runner.phase;
        draw(&mut runner, 0.2, true, false).drop_without_applying_deltas();
        assert_eq!(runner.phase, before);
        draw(&mut runner, 0.3, false, true).drop_without_applying_deltas();
        assert_eq!(runner.phase, before);
        runner.pause_for_display_sleep();
        draw(&mut runner, 1.0, false, false).drop_without_applying_deltas();
        draw(&mut runner, 2.0, false, false).drop_without_applying_deltas();
        assert_eq!(runner.phase, before);
        assert!(runner.sleeping);
    }

    #[test]
    fn animation_wakes_are_bounded_and_stop_until_real_input_after_sleep() {
        fn pass(
            runner: &mut Runner,
            ctx: &egui::Context,
            time: f64,
            hidden: bool,
            surprised: bool,
            events: Vec<egui::Event>,
        ) -> Duration {
            let mut input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 80.0))),
                events,
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .occluded = Some(hidden);
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    runner.show(
                        ui,
                        if surprised {
                            Mood::Surprised
                        } else {
                            Mood::Content
                        },
                    );
                });
            });
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            output.drop_without_applying_deltas();
            delay
        }
        let mut runner = Runner::default();
        let ctx = egui::Context::default();
        for index in 0..6 {
            let delay = pass(&mut runner, &ctx, index as f64 * 0.1, false, false, vec![]);
            if index >= 3 {
                assert!(delay >= Duration::from_millis(99) && delay <= Duration::from_millis(101));
            }
        }
        for (hidden, surprised) in [(true, false), (false, true)] {
            for index in 0..4 {
                let delay = pass(
                    &mut runner,
                    &ctx,
                    1.0 + index as f64 * 0.1,
                    hidden,
                    surprised,
                    vec![],
                );
                if index >= 2 {
                    assert_eq!(delay, Duration::MAX);
                }
            }
        }
        runner.pause_for_display_sleep();
        for index in 0..4 {
            let delay = pass(
                &mut runner,
                &ctx,
                2.0 + index as f64 * 0.1,
                false,
                false,
                vec![],
            );
            if index >= 2 {
                assert_eq!(delay, Duration::MAX);
            }
        }
        assert!(runner.sleeping);
        pass(
            &mut runner,
            &ctx,
            3.0,
            false,
            false,
            vec![egui::Event::PointerMoved(Pos2::new(100.0, 50.0))],
        );
        assert!(!runner.sleeping);
    }

    #[test]
    fn yawn_opens_holds_and_closes_a_toothy_mouth_in_both_directions() {
        assert_eq!(
            [0.0, 0.16, 0.40, 0.60, 0.85, 1.0].map(yawn_opening),
            [0, 5, 9, 9, 4, 0]
        );
        for facing in [false, true] {
            for progress in [0.0, 0.5, 1.0] {
                let ctx = egui::Context::default();
                let output = ctx.run_ui(Default::default(), |ui| {
                    draw_scene(
                        ui.painter(),
                        Pos2::ZERO,
                        facing,
                        true,
                        Mood::Content,
                        Some(Playing {
                            kind: Antic::Yawn,
                            elapsed: progress * Antic::Yawn.duration(),
                        }),
                        crate::theme::Palette::new(true),
                    );
                });
                let rectangles = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Rect(rectangle) => Some(rectangle),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let teeth = rectangles
                    .iter()
                    .filter(|rect| rect.fill == Color32::from_rgb(255, 237, 182))
                    .count();
                assert_eq!(teeth, if progress == 0.5 { 4 } else { 0 });
                if progress == 0.5 {
                    assert!(
                        rectangles
                            .iter()
                            .any(|rect| rect.fill == Color32::from_rgb(93, 44, 61)
                                && rect.rect.height() >= 9.0)
                    );
                }
                output.drop_without_applying_deltas();
            }
        }
    }

    #[test]
    fn cartoon_sequence_shows_distinct_props_then_rolls_onto_the_back() {
        let frames = [
            (Antic::Inject, 0.5),
            (Antic::Inject, 2.8),
            (Antic::Drugged, 2.0),
        ];
        for facing_right in [false, true] {
            for (index, (kind, elapsed)) in frames.into_iter().enumerate() {
                let ctx = egui::Context::default();
                let origin = Pos2::new(40.0, 30.0);
                let output = ctx.run_ui(Default::default(), |ui| {
                    draw_scene(
                        ui.painter(),
                        origin,
                        facing_right,
                        true,
                        Mood::Content,
                        Some(Playing { kind, elapsed }),
                        crate::theme::Palette::new(true),
                    );
                });
                let pixels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Rect(pixel) => Some(pixel),
                        _ => None,
                    })
                    .collect();
                let has = |colour| pixels.iter().any(|pixel| pixel.fill == colour);
                assert_eq!(has(Color32::from_rgb(204, 66, 81)), index == 0);
                assert_eq!(has(Color32::from_rgb(112, 132, 164)), index == 0);
                assert_eq!(has(Color32::from_rgb(149, 89, 50)), index == 1);
                assert_eq!(has(Color32::BLACK), index == 1);
                if index == 2 {
                    let muzzle = pixels
                        .iter()
                        .find(|pixel| pixel.fill == Color32::from_rgb(191, 176, 194))
                        .unwrap();
                    assert!((muzzle.rect.top() - (origin.y + SCALE)).abs() <= SCALE);
                    assert!(has(Color32::from_rgb(207, 147, 163)));
                    assert_eq!(
                        pixels
                            .iter()
                            .filter(|pixel| {
                                pixel.fill == HIPPO_OUTLINE
                                    && pixel.rect.top() < origin.y + 5.0
                                    && pixel.rect.width() == 4.0 * SCALE
                            })
                            .count(),
                        4
                    );
                }
                output.drop_without_applying_deltas();
            }
        }
        assert_eq!(tumble_roll(0.0), 1.0);
        assert_eq!(tumble_roll(1.0), -1.0);
        assert_eq!(tumble_roll(4.0), -1.0);
        assert_eq!(tumble_roll(5.0), 1.0);
    }

    #[test]
    #[ignore = "writes a local preview image for visual review"]
    fn render_hippo_preview() {
        let palette = crate::theme::Palette::new(true);
        let mut preview =
            image::RgbaImage::from_pixel(480, 64, image::Rgba(palette.background.to_array()));
        let ctx = egui::Context::default();
        let output = ctx.run_ui(Default::default(), |ui| {
            for (index, playing) in [
                None,
                Some(Playing {
                    kind: Antic::Yawn,
                    elapsed: 1.3,
                }),
                Some(Playing {
                    kind: Antic::Inject,
                    elapsed: 0.6,
                }),
                Some(Playing {
                    kind: Antic::Inject,
                    elapsed: 2.8,
                }),
                Some(Playing {
                    kind: Antic::Drugged,
                    elapsed: 2.0,
                }),
            ]
            .into_iter()
            .enumerate()
            {
                draw_scene(
                    ui.painter(),
                    Pos2::new(9.0 + 94.0 * index as f32, 5.0),
                    true,
                    true,
                    Mood::Content,
                    playing,
                    palette,
                );
            }
        });
        for shape in &output.shapes {
            if let egui::epaint::Shape::Rect(pixel) = &shape.shape {
                for y in pixel.rect.top() as u32..pixel.rect.bottom() as u32 {
                    for x in pixel.rect.left() as u32..pixel.rect.right() as u32 {
                        preview.put_pixel(x, y, image::Rgba(pixel.fill.to_array()));
                    }
                }
            }
        }
        output.drop_without_applying_deltas();
        preview.save(".build/hippo-footer-preview.png").unwrap();
        image::imageops::resize(&preview, 1920, 256, image::imageops::FilterType::Nearest)
            .save(".build/hippo-footer-preview-4x.png")
            .unwrap();
    }

    #[test]
    fn four_separate_feet_remain_visible_in_both_directions_and_strides() {
        for facing in [false, true] {
            for stride in [false, true] {
                for mood in [Mood::Content, Mood::Surprised] {
                    let ctx = egui::Context::default();
                    let output = ctx.run_ui(Default::default(), |ui| {
                        draw_hippo(
                            ui.painter(),
                            Pos2::ZERO,
                            facing,
                            stride,
                            mood,
                            crate::theme::Palette::new(true),
                        );
                    });
                    let mut feet: Vec<_> = output
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            egui::epaint::Shape::Rect(pixel)
                                if pixel.fill == HIPPO_OUTLINE
                                    && pixel.rect.top() < 23.5 * SCALE
                                    && pixel.rect.bottom() > 23.5 * SCALE =>
                            {
                                Some(pixel.rect)
                            }
                            _ => None,
                        })
                        .collect();
                    feet.sort_by(|a, b| a.left().total_cmp(&b.left()));
                    assert_eq!(feet.len(), 4);
                    assert!(feet.windows(2).all(|pair| pair[0].right() < pair[1].left()));
                    let pair_gap = feet[2].left() - feet[1].right();
                    assert!(pair_gap >= 6.0 * SCALE);
                    assert!(feet[1].right() < SPRITE_SIZE.x / 2.0);
                    assert!(feet[2].left() > SPRITE_SIZE.x / 2.0);
                    for foot in feet {
                        assert!(output.shapes.iter().any(|shape| {
                            matches!(&shape.shape, egui::epaint::Shape::Rect(pixel)
                                if pixel.fill == HIPPO_BODY
                                    && pixel.rect.bottom() == foot.bottom() - SCALE
                                    && pixel.rect.left() > foot.left()
                                    && pixel.rect.right() < foot.right())
                        }));
                        if foot.bottom() == 25.0 * SCALE {
                            let points = [19.5, 20.5, 21.5, 22.5];
                            for y in points {
                                let point = Pos2::new(foot.center().x, y * SCALE);
                                let colour = output.shapes.iter().rev().find_map(|shape| {
                                    match &shape.shape {
                                        egui::epaint::Shape::Rect(pixel)
                                            if pixel.rect.contains(point) =>
                                        {
                                            Some(pixel.fill)
                                        }
                                        _ => None,
                                    }
                                });
                                assert_eq!(
                                    colour,
                                    Some(HIPPO_BODY),
                                    "Seam at the near-leg joint: {point:?}"
                                );
                            }
                        }
                    }
                    output.drop_without_applying_deltas();
                }
            }
        }
    }

    #[test]
    fn hippo_pixels_fit_the_footer_in_each_mood_direction_and_theme() {
        for dark in [true, false] {
            for mood in [
                Mood::Content,
                Mood::Curious,
                Mood::Thinking,
                Mood::Happy,
                Mood::Worried,
                Mood::Surprised,
                Mood::Dazed,
            ] {
                for facing_right in [true, false] {
                    for stride in [true, false] {
                        let ctx = egui::Context::default();
                        let origin = Pos2::new(20.0, 20.0);
                        let bounds = Rect::from_min_size(origin, SPRITE_SIZE);
                        let output = ctx.run_ui(Default::default(), |ui| {
                            draw_hippo(
                                ui.painter(),
                                origin,
                                facing_right,
                                stride,
                                mood,
                                crate::theme::Palette::new(dark),
                            );
                        });
                        let mut rectangles = 0;
                        for shape in &output.shapes {
                            if let egui::epaint::Shape::Rect(shape) = &shape.shape {
                                rectangles += 1;
                                assert!(bounds.contains_rect(shape.rect));
                            }
                        }
                        assert!(rectangles >= 10);
                        output.drop_without_applying_deltas();
                    }
                }
            }
        }
    }

    #[test]
    fn reactions_expire_and_never_override_sleep_errors_or_ongoing_operations() {
        let mut runner = Runner::default();
        runner.react(Mood::Happy);
        let deadline = runner.reaction.unwrap().1;
        let before = deadline - Duration::from_millis(1);
        assert_eq!(runner.mood_at(Mood::Content, before), Mood::Happy);
        assert_eq!(runner.mood_at(Mood::Worried, before), Mood::Worried);
        assert_eq!(runner.mood_at(Mood::Thinking, before), Mood::Thinking);
        assert_eq!(runner.mood_at(Mood::Surprised, before), Mood::Surprised);
        assert_eq!(runner.mood_at(Mood::Content, deadline), Mood::Content);
        assert!(runner.reaction.is_none());
        runner.pause_for_display_sleep();
        runner.react(Mood::Curious);
        assert_eq!(runner.mood_at(Mood::Worried, before), Mood::Surprised);
    }

    #[test]
    fn every_antic_is_clipped_to_the_footer_at_both_edges_in_both_themes() {
        for dark in [true, false] {
            for facing_right in [true, false] {
                for kind in [
                    Antic::Jump,
                    Antic::Graze,
                    Antic::Yawn,
                    Antic::Bump,
                    Antic::Smoke,
                    Antic::Inject,
                    Antic::Drugged,
                    Antic::Fire,
                    Antic::SmokeFire,
                    Antic::Poop,
                ] {
                    for progress in [0.0, 0.25, 0.5, 0.75, 0.99] {
                        for x in [0.0, 200.0 - SPRITE_SIZE.x] {
                            let ctx = egui::Context::default();
                            let lane = Rect::from_min_size(
                                Pos2::ZERO,
                                Vec2::new(200.0, FOOTER_LANE_HEIGHT as f32),
                            );
                            let output = ctx.run_ui(
                                egui::RawInput {
                                    screen_rect: Some(lane),
                                    ..Default::default()
                                },
                                |ui| {
                                    let painter = ui.painter().with_clip_rect(lane);
                                    draw_scene(
                                        &painter,
                                        Pos2::new(x, FOOTER_LANE_HEIGHT as f32 - SPRITE_SIZE.y),
                                        facing_right,
                                        true,
                                        Mood::Content,
                                        Some(Playing {
                                            kind,
                                            elapsed: progress * kind.duration(),
                                        }),
                                        crate::theme::Palette::new(dark),
                                    );
                                },
                            );
                            let mut rectangles = 0;
                            for shape in &output.shapes {
                                if let egui::epaint::Shape::Rect(rectangle) = &shape.shape {
                                    rectangles += 1;
                                    assert!(rectangle.rect.is_finite());
                                    assert!(lane.contains_rect(shape.clip_rect));
                                }
                            }
                            assert!(rectangles >= 10, "Missing hippo: {kind:?}");
                            output.drop_without_applying_deltas();
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hiding_or_sleeping_does_not_advance_idle_antics_and_reactions_cancel_them() {
        let mut runner = Runner::default();
        runner.antics.playing = Some(Playing {
            kind: Antic::Jump,
            elapsed: 0.25,
        });
        draw(&mut runner, 1.0, true, false).drop_without_applying_deltas();
        draw(&mut runner, 1000.0, true, false).drop_without_applying_deltas();
        assert_eq!(runner.antics.playing.unwrap().elapsed, 0.25);
        draw(&mut runner, 1001.0, false, true).drop_without_applying_deltas();
        assert!(runner.antics.playing.is_none());
        runner.antics.playing = Some(Playing {
            kind: Antic::Fire,
            elapsed: 0.0,
        });
        runner.pause_for_display_sleep();
        assert!(runner.antics.playing.is_none());
    }

    #[test]
    fn each_hippo_emotion_has_a_distinct_expression() {
        let mut poses = Vec::new();
        for mood in [
            Mood::Content,
            Mood::Curious,
            Mood::Thinking,
            Mood::Happy,
            Mood::Worried,
            Mood::Surprised,
            Mood::Dazed,
        ] {
            let ctx = egui::Context::default();
            let output = ctx.run_ui(Default::default(), |ui| {
                draw_hippo(
                    ui.painter(),
                    Pos2::ZERO,
                    true,
                    true,
                    mood,
                    crate::theme::Palette::new(true),
                );
            });
            let rectangles: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::epaint::Shape::Rect(shape) = &shape.shape {
                        Some((shape.rect, shape.fill))
                    } else {
                        None
                    }
                })
                .collect();
            assert!(!rectangles.is_empty());
            assert!(
                !poses.contains(&rectangles),
                "Duplicate hippo expression: {mood:?}"
            );
            poses.push(rectangles);
            output.drop_without_applying_deltas();
        }
    }
}
