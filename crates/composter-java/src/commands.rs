//! Java's Brigadier tree for the commands advertised by the core.

use composter_core::session::CommandInfo;
use composter_java_protocol::packets::play::clientbound::{ArgumentParser, CommandNode, Commands};

struct Tree(Vec<CommandNode>);

impl Tree {
    fn push(&mut self, node: CommandNode) -> i32 {
        let index = self.0.len() as i32;
        self.0.push(node);
        index
    }

    fn literal(&mut self, name: &str, executable: bool, children: Vec<i32>) -> i32 {
        self.push(CommandNode::Literal {
            name: name.into(),
            executable,
            children,
        })
    }

    fn argument(
        &mut self,
        name: &str,
        parser: ArgumentParser,
        executable: bool,
        ask_server: bool,
        children: Vec<i32>,
    ) -> i32 {
        self.push(CommandNode::Argument {
            name: name.into(),
            parser,
            executable,
            ask_server,
            children,
        })
    }

    fn players(&mut self, name: &str, single: bool, executable: bool, children: Vec<i32>) -> i32 {
        self.argument(
            name,
            ArgumentParser::Players { single },
            executable,
            true,
            children,
        )
    }

    fn text(&mut self, name: &str) -> i32 {
        self.argument(name, ArgumentParser::GreedyString, true, false, Vec::new())
    }

    fn builtin(&mut self, name: &str, signed: bool) -> (bool, Vec<i32>) {
        use ArgumentParser::{BlockPos, PositiveInteger, ResourceLocation, Vec3, Word};

        match name {
            "summon" => {
                let pos = self.argument("pos", Vec3, true, false, vec![]);
                (
                    false,
                    vec![self.argument("entity", ResourceLocation, true, true, vec![pos])],
                )
            }
            "difficulty" => (
                true,
                ["peaceful", "easy", "normal", "hard"]
                    .into_iter()
                    .map(|d| self.literal(d, true, vec![]))
                    .collect(),
            ),
            "fill" | "setblock" => {
                let mut modes = vec![
                    self.literal("keep", true, vec![]),
                    self.literal("destroy", true, vec![]),
                    self.literal("strict", true, vec![]),
                ];
                if name == "fill" {
                    modes.push(self.literal("hollow", true, vec![]));
                    modes.push(self.literal("outline", true, vec![]));
                    let filter =
                        self.argument("filter", ArgumentParser::BlockPredicate, true, true, vec![]);
                    modes.push(self.literal("replace", true, vec![filter]));
                } else {
                    modes.push(self.literal("replace", true, vec![]));
                }
                let block = self.argument("block", ArgumentParser::BlockState, true, true, modes);
                let pos = self.argument("pos", BlockPos, false, false, vec![block]);
                if name == "fill" {
                    (
                        false,
                        vec![self.argument("from", BlockPos, false, false, vec![pos])],
                    )
                } else {
                    (false, vec![pos])
                }
            }
            "execute" => {
                let cmd =
                    self.argument("command", ArgumentParser::GreedyString, true, true, vec![]);
                (false, vec![self.literal("run", false, vec![cmd])])
            }
            "list" => (true, vec![self.literal("uuids", true, vec![])]),
            "save-all" => (true, vec![self.literal("flush", true, vec![])]),
            "clear" => {
                let count = self.argument(
                    "maxCount",
                    ArgumentParser::NonnegativeInteger,
                    true,
                    false,
                    vec![],
                );
                let item = self.argument(
                    "item",
                    ArgumentParser::ItemPredicate,
                    true,
                    true,
                    vec![count],
                );
                (true, vec![self.players("targets", false, true, vec![item])])
            }
            "kill" => (
                true,
                vec![self.argument("targets", ArgumentParser::Entities, true, true, Vec::new())],
            ),
            "op" | "deop" => (
                false,
                vec![self.players("targets", false, true, Vec::new())],
            ),
            "gamemode" => {
                let target = self.players("targets", false, true, Vec::new());
                let modes = ["survival", "creative", "adventure", "spectator"];
                let mut branches: Vec<_> = modes
                    .into_iter()
                    .map(|mode| self.literal(mode, true, vec![target]))
                    .collect();
                // The core also accepts the numeric spellings 0, 1, 2 and 3.
                branches.push(self.argument("mode", Word, true, false, vec![target]));
                (false, branches)
            }
            "give" => {
                let count = self.argument("count", PositiveInteger, true, false, Vec::new());
                let item =
                    self.argument("item", ArgumentParser::ItemStack, true, true, vec![count]);
                (
                    false,
                    vec![self.players("targets", false, false, vec![item])],
                )
            }
            "help" => (
                true,
                vec![self.argument("command", ResourceLocation, true, true, Vec::new())],
            ),
            "me" | "say" | "teammsg" | "tm" if signed => {
                let arg = if name == "me" { "action" } else { "message" };
                (false, vec![self.argument(arg, ArgumentParser::Message, true, false, vec![])])
            }
            "kick" | "ban" | "ban-ip" if signed => {
                let reason = self.argument("reason", ArgumentParser::Message, true, false, vec![]);
                let target = match name {
                    "kick" => self.players("targets", false, true, vec![reason]),
                    "ban" => self.argument("targets", ArgumentParser::GameProfile, true, true, vec![reason]),
                    _ => self.argument("target", Word, true, true, vec![reason]),
                };
                (false, vec![target])
            }
            "kick" => {
                let reason = self.text("reason");
                (
                    false,
                    vec![self.players("target", true, true, vec![reason])],
                )
            }
            "me" | "say" => (false, vec![self.text("message")]),
            "msg" | "tell" | "w" => {
                let message = if signed {
                    self.argument("message", ArgumentParser::Message, true, false, vec![])
                } else {
                    self.text("message")
                };
                (
                    false,
                    vec![self.players("targets", false, false, vec![message])],
                )
            }
            "setworldspawn" => {
                let rotation =
                    self.argument("rotation", ArgumentParser::Rotation, true, false, vec![]);
                (
                    true,
                    vec![self.argument("pos", BlockPos, true, false, vec![rotation])],
                )
            }
            "spawnpoint" => {
                let angle = self.argument("angle", Word, true, false, vec![]);
                let pos = self.argument("pos", BlockPos, true, false, vec![angle]);
                (true, vec![self.players("targets", false, true, vec![pos])])
            }
            "worldborder" => (false, vec![self.text("arguments")]),
            "teleport" | "tp" => {
                let rotation =
                    self.argument("rotation", ArgumentParser::Rotation, true, false, vec![]);
                let look_at = self.argument("facingLocation", Vec3, true, false, vec![]);
                let facing = self.literal("facing", false, vec![look_at]);
                let pos = self.argument("location", Vec3, true, false, vec![rotation, facing]);
                let self_pos = self.argument("location", Vec3, true, false, vec![]);
                let dest = self.players("destination", true, true, Vec::new());
                let targets = self.players("targets", false, true, vec![pos, dest]);
                (false, vec![self_pos, targets])
            }
            "recipe" => {
                let key = self.argument("recipe", ResourceLocation, true, true, vec![]);
                let all = self.literal("*", true, vec![]);
                let targets = self.players("targets", false, false, vec![key, all]);
                let give = self.literal("give", false, vec![targets]);
                let take = self.literal("take", false, vec![targets]);
                (false, vec![give, take])
            }
            "time" => {
                let ticks = self.argument(
                    "ticks",
                    ArgumentParser::Time { minimum: i32::MIN },
                    true,
                    false,
                    vec![],
                );
                let add = self.literal("add", false, vec![ticks]);
                let marker = self.argument("timemarker", ResourceLocation, true, true, vec![]);
                let value = self.argument(
                    "time",
                    ArgumentParser::Time { minimum: 0 },
                    true,
                    false,
                    vec![],
                );
                let set = self.literal("set", false, vec![value, marker]);
                let repeat = self.literal("repetition", true, vec![]);
                let timeline =
                    self.argument("timeline", ResourceLocation, true, true, vec![repeat]);
                let time = self.literal("time", true, vec![]);
                let query = self.literal("query", false, vec![time, timeline]);
                let pause = self.literal("pause", true, vec![]);
                let resume = self.literal("resume", true, vec![]);
                let number = self.argument("rate", Word, true, false, vec![]);
                let rate = self.literal("rate", false, vec![number]);
                let mut actions = vec![set, add, query, pause, resume, rate];
                let clock = self.literal("minecraft:overworld", false, actions.clone());
                let short_clock = self.literal("overworld", false, actions.clone());
                let of = self.literal("of", false, vec![clock, short_clock]);
                let gametime = self.literal("gametime", true, vec![]);
                let daytime = self.literal("daytime", true, vec![]);
                actions[2] = self.literal("query", false, vec![time, timeline, gametime, daytime]);
                actions.push(of);
                (false, actions)
            }
            _ => (true, Vec::new()),
        }
    }
}

pub(crate) fn tree(commands: &[CommandInfo], signed: bool) -> Commands {
    let mut tree = Tree(Vec::new());
    let mut roots = Vec::with_capacity(commands.len());
    for command in commands {
        let (executable, children) = if command.is_extension {
            let args = tree.argument("args", ArgumentParser::GreedyString, true, true, Vec::new());
            (true, vec![args])
        } else {
            tree.builtin(&command.name, signed)
        };
        roots.push(tree.literal(&command.name, executable, children));
    }
    let root_index = tree.push(CommandNode::Root { children: roots });
    Commands {
        nodes: tree.0,
        root_index,
    }
}
