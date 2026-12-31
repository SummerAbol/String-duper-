use horizon_mod_sdk::server::{
    Args, BlockPos, Player, Registration, ServerMod, players, server_commands, world,
};
use horizon_mod_sdk::storage;

const FILE: &str = "hooks.txt";
const MAX_HOOKS: usize = 64;

type Pos = [i32; 3];

struct StringDuper {
    hooks: Vec<(String, Pos)>,
}

fn name(state: &str) -> &str {
    let id = state.split('[').next().unwrap_or("");
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn property<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    let list = state.split_once('[')?.1.trim_end_matches(']');
    list.split(',').find_map(|p| p.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

fn facing(state: &str) -> Option<Pos> {
    match property(state, "facing")? {
        "north" => Some([0, 0, -1]),
        "south" => Some([0, 0, 1]),
        "west" => Some([-1, 0, 0]),
        "east" => Some([1, 0, 0]),
        _ => None,
    }
}

fn read(dim: &str, [x, y, z]: Pos) -> Option<String> {
    world::get_block(dim, x, y, z)
}

fn around([x, y, z]: Pos, wide: i32, high: i32) -> impl Iterator<Item = Pos> {
    (-wide..=wide).flat_map(move |dx| {
        (-high..=high).flat_map(move |dy| (-wide..=wide).map(move |dz| [x + dx, y + dy, z + dz]))
    })
}

fn triggered(dim: &str, hook: Pos) -> bool {
    around(hook, 3, 2).any(|at| {
        let Some(lever) = read(dim, at) else { return false };
        if name(&lever) != "lever" || property(&lever, "powered") != Some("true") {
            return false;
        }
        let Some(out) = facing(&lever) else { return false };
        let under = [at[0] - out[0], at[1] - 1, at[2] - out[2]];
        read(dim, under)
            .is_some_and(|b| name(&b).ends_with("trapdoor") && property(&b, "open") == Some("true"))
    })
}

fn wires(dim: &str, hook: Pos) -> Option<Vec<Pos>> {
    let first = read(dim, hook).filter(|b| name(b) == "tripwire_hook")?;
    let step = facing(&first)?;
    let mut found = Vec::new();
    for n in 1..=43 {
        let at = [hook[0] + step[0] * n, hook[1], hook[2] + step[2] * n];
        let block = read(dim, at)?;
        if name(&block) == "tripwire_hook" {
            let back = facing(&block)?;
            return (back == [-step[0], 0, -step[2]] && !found.is_empty()).then_some(found);
        }
        if name(&block) != "tripwire" || property(&block, "attached") != Some("true") {
            return None;
        }
        found.push(at);
    }
    None
}

fn wet(dim: &str, [x, y, z]: Pos) -> bool {
    [[1, 0, 0], [-1, 0, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1], [0, 1, 0]]
        .iter()
        .any(|s| {
            read(dim, [x + s[0], y + s[1], z + s[2]])
                .is_some_and(|b| matches!(name(&b), "water" | "water_cauldron"))
        })
}

impl StringDuper {
    fn register(&mut self, dim: &str, center: Pos) {
        let before = self.hooks.len();
        for at in around(center, 6, 3) {
            let entry = (dim.to_string(), at);
            if self.hooks.len() < MAX_HOOKS
                && !self.hooks.contains(&entry)
                && read(dim, at).is_some_and(|b| name(&b) == "tripwire_hook")
            {
                self.hooks.push(entry);
            }
        }
        if self.hooks.len() != before {
            self.save();
        }
    }

    fn save(&self) {
        let text: String = self
            .hooks
            .iter()
            .map(|(d, [x, y, z])| format!("{d} {x} {y} {z}\n"))
            .collect();
        let _ = storage::set(FILE, text.as_bytes());
    }

    fn placed(&mut self, player: &Player, pos: BlockPos, state: &str) {
        if matches!(name(state), "tripwire_hook" | "lever" | "tripwire") {
            self.register(&player.dimension, [pos.x, pos.y, pos.z]);
        }
    }
}

impl ServerMod for StringDuper {
    fn init() -> Result<(Self, Registration), String> {
        let text = storage::get(FILE).and_then(|v| String::from_utf8(v).ok()).unwrap_or_default();
        let hooks = text
            .lines()
            .filter_map(|line| {
                let mut p = line.split(' ');
                let dim = p.next()?.to_string();
                let mut n = || p.next()?.parse::<i32>().ok();
                Some((dim, [n()?, n()?, n()?]))
            })
            .collect();
        let registration = Registration::new().on_tick().on_blocks().command("stringduper");
        Ok((StringDuper { hooks }, registration))
    }

    fn block_placed(&mut self, player: &Player, pos: BlockPos, state: &str) {
        self.placed(player, pos, state);
    }

    fn block_used(&mut self, player: &Player, pos: BlockPos, _face: &str, state: &str, _held: Option<&str>) {
        self.placed(player, pos, state);
    }

    fn command(&mut self, player: &Player, _name: &str, _args: &Args) -> Result<Option<String>, String> {
        let at = [player.x, player.y, player.z].map(|v| v.floor() as i32);
        self.register(&player.dimension, at);
        Ok(Some(format!("String Duper knows {} hooks", self.hooks.len())))
    }

    fn tick(&mut self, tick: u64) {
        if tick % 20 != 0 {
            return;
        }
        let online = players::online();
        let mut used: Vec<(&str, Pos)> = Vec::new();
        let mut commands = 0;
        for (dim, hook) in &self.hooks {
            let near = online.iter().any(|p| {
                let d = [p.x - f64::from(hook[0]), p.y - f64::from(hook[1]), p.z - f64::from(hook[2])];
                p.dimension == *dim && d.iter().map(|v| v * v).sum::<f64>() <= 64.0 * 64.0
            });
            if !near || commands >= 32 {
                continue;
            }
            let Some(line) = wires(dim, *hook) else { continue };
            if line.iter().any(|&w| used.contains(&(dim.as_str(), w))) {
                continue;
            }
            let Some(&[x, y, z]) = line.iter().find(|&&w| wet(dim, w)) else { continue };
            if triggered(dim, *hook) {
                used.extend(line.iter().map(|&w| (dim.as_str(), w)));
                commands += 1;
                let command = format!(
                    "execute in {dim} positioned {x} {y} {z} run summon minecraft:item ~0.5 ~0.5 ~0.5 {{Item:{{id:\"minecraft:string\",count:4}},PickupDelay:10s}}"
                );
                let _ = server_commands::run(&command, None, 2);
            }
        }
    }
}

horizon_mod_sdk::export_server_mod!(StringDuper);
