// [Axiom Verification Receipt] All formal contracts proved by SMT solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Player {
    pub pos: Vec2,
    pub hp: i64,
    pub max_hp: i64,
    pub exp: i64,
    pub level: i64,
    pub speed: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monster {
    pub id: i64,
    pub pos: Vec2,
    pub hp: i64,
    pub speed: f64,
    pub kind: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projectile {
    pub pos: Vec2,
    pub vel: Vec2,
    pub damage: i64,
    pub pierce: i64,
    pub lifetime: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gem {
    pub pos: Vec2,
    pub exp_val: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameState {
    pub player: Player,
    pub score: i64,
    pub is_game_over: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerInput {
    pub move_x: f64,
    pub move_y: f64,
    pub is_firing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntityKind {
    Player,
    Monster,
    Projectile,
    Gem,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VisualEventKind {
    Spawn,
    Despawn,
    Hit,
    Death,
    Shot,
    Pickup,
    LevelUp,
    GameOver,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntitySnapshot {
    pub id: i64,
    pub kind: EntityKind,
    pub x: f64,
    pub y: f64,
    pub hp: i64,
    pub max_hp: i64,
    pub exp: i64,
    pub level: i64,
    pub score: i64,
    pub sprite_id: i64,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualEvent {
    pub kind: VisualEventKind,
    pub entity_id: i64,
    pub asset_id: i64,
    pub x: f64,
    pub y: f64,
    pub value: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerStats {
    pub hp: i64,
    pub max_hp: i64,
    pub exp: i64,
    pub level: i64,
}

pub fn distance_sq(p1: Vec2, p2: Vec2) -> f64 {
    {
        let dx = p1.x - p2.x;
        let dy = p1.y - p2.y;
        dx * dx + dy * dy
    }
}

pub fn check_collision(p1: Vec2, r1: f64, p2: Vec2, r2: f64) -> bool {
    distance_sq(p1, p2) <= (r1 + r2) * (r1 + r2)
}

pub fn hp_after_delta_unclamped(current: i64, delta: i64) -> i64 {
    debug_assert!(
        current >= -1000000000,
        "requires clause failed: current >= -1000000000"
    );
    debug_assert!(
        current <= 1000000000,
        "requires clause failed: current <= 1000000000"
    );
    debug_assert!(
        delta >= -1000000000,
        "requires clause failed: delta >= -1000000000"
    );
    debug_assert!(
        delta <= 1000000000,
        "requires clause failed: delta <= 1000000000"
    );
    let result = { current + delta };
    debug_assert!(
        result == current + delta,
        "ensures clause failed: result == current + delta"
    );
    debug_assert!(
        result >= -2000000000,
        "ensures clause failed: result >= -2000000000"
    );
    debug_assert!(
        result <= 2000000000,
        "ensures clause failed: result <= 2000000000"
    );
    result
}

pub fn clamp_hp(current: i64, delta: i64, max_hp: i64) -> i64 {
    debug_assert!(
        current >= -1000000000,
        "requires clause failed: current >= -1000000000"
    );
    debug_assert!(
        current <= 1000000000,
        "requires clause failed: current <= 1000000000"
    );
    debug_assert!(
        delta >= -1000000000,
        "requires clause failed: delta >= -1000000000"
    );
    debug_assert!(
        delta <= 1000000000,
        "requires clause failed: delta <= 1000000000"
    );
    debug_assert!(max_hp >= 0, "requires clause failed: max_hp >= 0");
    debug_assert!(
        max_hp <= 1000000000,
        "requires clause failed: max_hp <= 1000000000"
    );
    let result = {
        {
            let candidate = hp_after_delta_unclamped(current, delta);
            match candidate < 0 {
                true => 0,
                false => match candidate > max_hp {
                    true => max_hp,
                    false => candidate,
                },
            }
        }
    };
    debug_assert!(result >= 0, "ensures clause failed: result >= 0");
    debug_assert!(result <= max_hp, "ensures clause failed: result <= max_hp");
    debug_assert!(current + delta < 0 || current + delta > max_hp || result == current + delta, "ensures clause failed: current + delta < 0 || current + delta > max_hp || result == current + delta");
    debug_assert!(
        current + delta >= 0 || result == 0,
        "ensures clause failed: current + delta >= 0 || result == 0"
    );
    debug_assert!(
        current + delta <= max_hp || result == max_hp,
        "ensures clause failed: current + delta <= max_hp || result == max_hp"
    );
    result
}

pub fn calc_damage_reduction(armor: i64, raw_damage: i64) -> i64 {
    debug_assert!(armor >= 0, "requires clause failed: armor >= 0");
    debug_assert!(
        armor <= 1000000000,
        "requires clause failed: armor <= 1000000000"
    );
    debug_assert!(raw_damage >= 0, "requires clause failed: raw_damage >= 0");
    debug_assert!(
        raw_damage <= 1000000000,
        "requires clause failed: raw_damage <= 1000000000"
    );
    let result = {
        {
            let reduced = clamp_hp(raw_damage, -armor, raw_damage);
            match raw_damage == 0 {
                true => 0,
                false => match reduced == 0 {
                    true => 1,
                    false => reduced,
                },
            }
        }
    };
    debug_assert!(result >= 0, "ensures clause failed: result >= 0");
    debug_assert!(
        result <= raw_damage,
        "ensures clause failed: result <= raw_damage"
    );
    debug_assert!(
        raw_damage != 0 || result == 0,
        "ensures clause failed: raw_damage != 0 || result == 0"
    );
    debug_assert!(
        raw_damage == 0 || result >= 1,
        "ensures clause failed: raw_damage == 0 || result >= 1"
    );
    debug_assert!(
        armor != 0 || result == raw_damage,
        "ensures clause failed: armor != 0 || result == raw_damage"
    );
    result
}

pub fn move_position(pos: Vec2, dir_x: f64, dir_y: f64, speed: f64, dt: f64) -> Vec2 {
    Vec2 {
        x: pos.x + dir_x * speed * dt,
        y: pos.y + dir_y * speed * dt,
    }
}

pub fn exp_for_next_level(current_level: i64) -> i64 {
    debug_assert!(
        current_level >= 1,
        "requires clause failed: current_level >= 1"
    );
    debug_assert!(
        current_level <= 10000000,
        "requires clause failed: current_level <= 10000000"
    );
    let result = { current_level * 100 };
    debug_assert!(
        result == current_level * 100,
        "ensures clause failed: result == current_level * 100"
    );
    debug_assert!(result >= 100, "ensures clause failed: result >= 100");
    debug_assert!(
        result <= 1000000000,
        "ensures clause failed: result <= 1000000000"
    );
    result
}

pub fn can_level_up(current_exp: i64, level: i64) -> bool {
    debug_assert!(current_exp >= 0, "requires clause failed: current_exp >= 0");
    debug_assert!(
        current_exp <= 1000000000,
        "requires clause failed: current_exp <= 1000000000"
    );
    debug_assert!(level >= 1, "requires clause failed: level >= 1");
    debug_assert!(
        level <= 10000000,
        "requires clause failed: level <= 10000000"
    );
    let result = { current_exp >= level * 100 };
    debug_assert!(
        result == (current_exp >= level * 100),
        "ensures clause failed: result == (current_exp >= level * 100)"
    );
    result
}

pub fn step_player(player: Player, input: PlayerInput, dt: f64) -> Player {
    {
        let new_pos = move_position(player.pos, input.move_x, input.move_y, player.speed, dt);
        Player {
            pos: new_pos,
            hp: player.hp,
            max_hp: player.max_hp,
            exp: player.exp,
            level: player.level,
            speed: player.speed,
        }
    }
}

pub fn step_projectile(proj: Projectile, dt: f64) -> Projectile {
    Projectile {
        pos: Vec2 {
            x: proj.pos.x + proj.vel.x * dt,
            y: proj.pos.y + proj.vel.y * dt,
        },
        vel: proj.vel,
        damage: proj.damage,
        pierce: proj.pierce,
        lifetime: proj.lifetime - dt,
    }
}

pub fn is_projectile_alive(proj: Projectile) -> bool {
    proj.lifetime > 0.0
}

pub fn apply_monster_damage_hp(hp: i64, raw_damage: i64, armor: i64) -> i64 {
    debug_assert!(hp >= 0, "requires clause failed: hp >= 0");
    debug_assert!(hp <= 1000000000, "requires clause failed: hp <= 1000000000");
    debug_assert!(raw_damage >= 0, "requires clause failed: raw_damage >= 0");
    debug_assert!(
        raw_damage <= 1000000000,
        "requires clause failed: raw_damage <= 1000000000"
    );
    debug_assert!(armor >= 0, "requires clause failed: armor >= 0");
    debug_assert!(
        armor <= 1000000000,
        "requires clause failed: armor <= 1000000000"
    );
    let result = {
        {
            let eff_damage = calc_damage_reduction(armor, raw_damage);
            clamp_hp(hp, -eff_damage, hp)
        }
    };
    debug_assert!(result <= hp, "ensures clause failed: result <= hp");
    debug_assert!(result >= 0, "ensures clause failed: result >= 0");
    debug_assert!(
        !(raw_damage == 0) || result == hp,
        "ensures clause failed: !(raw_damage == 0) || result == hp"
    );
    debug_assert!(!(raw_damage > 0 && raw_damage > armor && hp >= raw_damage - armor) || result == hp - (raw_damage - armor), "ensures clause failed: !(raw_damage > 0 && raw_damage > armor && hp >= raw_damage - armor) || result == hp - (raw_damage - armor)");
    debug_assert!(!(raw_damage > 0 && raw_damage > armor && hp < raw_damage - armor) || result == 0, "ensures clause failed: !(raw_damage > 0 && raw_damage > armor && hp < raw_damage - armor) || result == 0");
    debug_assert!(!(raw_damage > 0 && raw_damage <= armor && hp >= 1) || result == hp - 1, "ensures clause failed: !(raw_damage > 0 && raw_damage <= armor && hp >= 1) || result == hp - 1");
    debug_assert!(
        !(raw_damage > 0 && raw_damage <= armor && hp < 1) || result == 0,
        "ensures clause failed: !(raw_damage > 0 && raw_damage <= armor && hp < 1) || result == 0"
    );
    result
}

pub fn apply_damage_to_monster(monster: Monster, raw_damage: i64, armor: i64) -> Monster {
    {
        let new_hp = apply_monster_damage_hp(monster.hp, raw_damage, armor);
        Monster {
            id: monster.id,
            pos: monster.pos,
            hp: new_hp,
            speed: monster.speed,
            kind: monster.kind,
        }
    }
}

pub fn apply_player_damage_hp(hp: i64, max_hp: i64, raw_damage: i64) -> i64 {
    debug_assert!(hp >= 0, "requires clause failed: hp >= 0");
    debug_assert!(hp <= max_hp, "requires clause failed: hp <= max_hp");
    debug_assert!(max_hp >= 0, "requires clause failed: max_hp >= 0");
    debug_assert!(
        max_hp <= 1000000000,
        "requires clause failed: max_hp <= 1000000000"
    );
    debug_assert!(raw_damage >= 0, "requires clause failed: raw_damage >= 0");
    debug_assert!(
        raw_damage <= 1000000000,
        "requires clause failed: raw_damage <= 1000000000"
    );
    let result = { clamp_hp(hp, -raw_damage, max_hp) };
    debug_assert!(result >= 0, "ensures clause failed: result >= 0");
    debug_assert!(result <= max_hp, "ensures clause failed: result <= max_hp");
    debug_assert!(
        !(hp >= raw_damage) || result == hp - raw_damage,
        "ensures clause failed: !(hp >= raw_damage) || result == hp - raw_damage"
    );
    debug_assert!(
        !(hp < raw_damage) || result == 0,
        "ensures clause failed: !(hp < raw_damage) || result == 0"
    );
    result
}

pub fn apply_damage_to_player(player: Player, raw_damage: i64) -> Player {
    {
        let new_hp = apply_player_damage_hp(player.hp, player.max_hp, raw_damage);
        Player {
            pos: player.pos,
            hp: new_hp,
            max_hp: player.max_hp,
            exp: player.exp,
            level: player.level,
            speed: player.speed,
        }
    }
}

pub fn apply_gem_pickup_stats(stats: PlayerStats, exp_gain: i64) -> PlayerStats {
    debug_assert!(stats.hp >= 0, "requires clause failed: stats.hp >= 0");
    debug_assert!(
        stats.hp <= stats.max_hp,
        "requires clause failed: stats.hp <= stats.max_hp"
    );
    debug_assert!(
        stats.max_hp >= 0,
        "requires clause failed: stats.max_hp >= 0"
    );
    debug_assert!(
        stats.max_hp <= 1000000000,
        "requires clause failed: stats.max_hp <= 1000000000"
    );
    debug_assert!(stats.exp >= 0, "requires clause failed: stats.exp >= 0");
    debug_assert!(
        stats.exp <= 1000000000,
        "requires clause failed: stats.exp <= 1000000000"
    );
    debug_assert!(stats.level >= 1, "requires clause failed: stats.level >= 1");
    debug_assert!(
        stats.level <= 10000000,
        "requires clause failed: stats.level <= 10000000"
    );
    debug_assert!(exp_gain >= 0, "requires clause failed: exp_gain >= 0");
    debug_assert!(
        exp_gain <= 1000000000,
        "requires clause failed: exp_gain <= 1000000000"
    );
    let result = {
        {
            let total_exp = stats.exp + exp_gain;
            let upgraded = match total_exp <= 1000000000 {
                true => can_level_up(total_exp, stats.level),
                false => true,
            };
            match upgraded {
                true => {
                    let next_level = stats.level + 1;
                    let next_max_hp = stats.max_hp + 20;
                    PlayerStats {
                        hp: next_max_hp,
                        max_hp: next_max_hp,
                        exp: total_exp,
                        level: next_level,
                    }
                }
                false => PlayerStats {
                    hp: stats.hp,
                    max_hp: stats.max_hp,
                    exp: total_exp,
                    level: stats.level,
                },
            }
        }
    };
    debug_assert!(
        result.exp == stats.exp + exp_gain,
        "ensures clause failed: result.exp == stats.exp + exp_gain"
    );
    debug_assert!(
        result.level >= stats.level,
        "ensures clause failed: result.level >= stats.level"
    );
    debug_assert!(result.hp >= 0, "ensures clause failed: result.hp >= 0");
    debug_assert!(
        result.hp <= result.max_hp,
        "ensures clause failed: result.hp <= result.max_hp"
    );
    debug_assert!(!(stats.exp + exp_gain >= stats.level * 100) || result.level == stats.level + 1 && result.max_hp == stats.max_hp + 20 && result.hp == stats.max_hp + 20, "ensures clause failed: !(stats.exp + exp_gain >= stats.level * 100) || result.level == stats.level + 1 && result.max_hp == stats.max_hp + 20 && result.hp == stats.max_hp + 20");
    debug_assert!(!(stats.exp + exp_gain < stats.level * 100) || result.level == stats.level && result.max_hp == stats.max_hp && result.hp == stats.hp, "ensures clause failed: !(stats.exp + exp_gain < stats.level * 100) || result.level == stats.level && result.max_hp == stats.max_hp && result.hp == stats.hp");
    result
}

pub fn apply_gem_pickup(player: Player, exp_gain: i64) -> Player {
    {
        let next = apply_gem_pickup_stats(
            PlayerStats {
                hp: player.hp,
                max_hp: player.max_hp,
                exp: player.exp,
                level: player.level,
            },
            exp_gain,
        );
        Player {
            pos: player.pos,
            hp: next.hp,
            max_hp: next.max_hp,
            exp: next.exp,
            level: next.level,
            speed: player.speed,
        }
    }
}

pub fn is_hp_depleted(hp: i64) -> bool {
    debug_assert!(
        hp >= -1000000000,
        "requires clause failed: hp >= -1000000000"
    );
    debug_assert!(hp <= 1000000000, "requires clause failed: hp <= 1000000000");
    let result = { hp <= 0 };
    debug_assert!(
        result == (hp <= 0),
        "ensures clause failed: result == (hp <= 0)"
    );
    result
}

pub fn is_game_over(player: Player) -> bool {
    is_hp_depleted(player.hp)
}
