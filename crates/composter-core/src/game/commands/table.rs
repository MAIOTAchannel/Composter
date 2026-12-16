//! The command table entries of the commands that live in their own modules.

use super::CoreCommand;

macro_rules! commands {
    ($(($name:literal, $usage:literal, $desc:literal, $op:literal)),* $(,)?) => {
        pub(super) const EXTRA_COMMANDS: &[CoreCommand] = &[
            $(CoreCommand { name: $name, usage: $usage, description: $desc, op_only: $op }),*
        ];
    };
}

commands! {
    ("advancement", "/advancement grant|revoke <targets> only|from|until|through|everything ...", "Gives or takes advancements from players", true),
    ("particle", "/particle <name> [<pos> <delta> <speed> <count> [force|normal] [<viewers>]]", "Creates particles", true),
    ("ride", "/ride <target> mount <vehicle> | dismount", "Mount or dismount entities", true),
    ("spectate", "/spectate [<target> [<player>]]", "Spectate an entity", true),
    ("loot", "/loot <target> <source>", "Drops items from a loot source", true),
    ("scoreboard", "/scoreboard objectives|players ...", "Manage scoreboard objectives and players", true),
    ("team", "/team list|add|remove|empty|join|leave|modify ...", "Controls teams", true),
    ("teammsg", "/teammsg <message...>", "Send a message to your team", false),
    ("tm", "/tm <message...>", "Send a message to your team", false),
    ("trigger", "/trigger <objective> [add|set <value>]", "Sets a trigger to be activated", false),
    ("tellraw", "/tellraw <targets> <message>", "Send a JSON message to players", true),
    ("title", "/title <targets> clear|reset|title|subtitle|actionbar|times ...", "Manage screen titles", true),
    ("bossbar", "/bossbar add|get|list|remove|set ...", "Creates and modifies bossbars", true),
    ("locate", "/locate structure|biome|poi <id>", "Locate the nearest structure, biome or point of interest", true),
    ("place", "/place feature|jigsaw|structure|template ...", "Place a feature, jigsaw, structure or template", true),
    ("forceload", "/forceload add|remove|query ...", "Force chunks to stay loaded", true),
    ("fillbiome", "/fillbiome <from> <to> <biome> [replace <filter>]", "Fill an area with a biome", true),
    ("enchant", "/enchant <targets> <enchantment> [<level>]", "Enchant the held item", true),
    ("attribute", "/attribute <target> <attribute> get|base|modifier ...", "Query and change entity attributes", true),
    ("swing", "/swing <targets> [mainhand|offhand]", "Make entities swing an arm", true),
    ("stopwatch", "/stopwatch create|query|restart|remove <id>", "Manage stopwatches", true),
    ("return", "/return <value> | fail | run <command>", "Set the result of the running command", true),
    ("perf", "/perf start|stop", "Capture a performance profile", true),
    ("debug", "/debug start|stop|function <name>", "Profile the tick loop", true),
    ("jfr", "/jfr start|stop", "Java Flight Recorder profiling", true),
    ("transfer", "/transfer <hostname> [<port>] [<players>]", "Send players to another server", true),
    ("data", "/data get|merge|modify|remove (entity|block|storage) ...", "Gets, modifies and removes NBT data", true),
    ("tag", "/tag <targets> add|remove|list [<name>]", "Controls entity tags", true),
    ("defaultgamemode", "/defaultgamemode <mode>", "Set the default game mode", true),
    ("random", "/random value|roll|reset ...", "Draw a random value", true),
    ("version", "/version", "Show the server version", true),
    ("save-on", "/save-on", "Enable automatic saving", true),
    ("save-off", "/save-off", "Disable automatic saving", true),
    ("setidletimeout", "/setidletimeout <minutes>", "Set the idle timeout", true),
    ("tick", "/tick query|rate|freeze|unfreeze|step|sprint", "Control the tick rate and freezing", true),
    ("whitelist", "/whitelist on|off|list|add|remove|reload", "Manage the whitelist", true),
    ("ban", "/ban <targets> [reason]", "Ban a player", true),
    ("ban-ip", "/ban-ip <ip> [reason]", "Ban an IP address", true),
    ("pardon", "/pardon <targets>", "Unban a player", true),
    ("pardon-ip", "/pardon-ip <ip>", "Unban an IP address", true),
    ("banlist", "/banlist [ips|players]", "List the bans", true),
    ("playsound", "/playsound <sound> <source> <targets> [pos] [volume] [pitch] [minVolume]", "Play a sound", true),
    ("stopsound", "/stopsound <targets> [<source> [<sound>]]", "Stop sounds", true),
    ("damage", "/damage <target> <amount> [<type>] [by <entity>]", "Apply damage", true),
    ("item", "/item replace entity <targets> <slot> with <item> [count]", "Replace items in slots", true),
    ("rotate", "/rotate <target> <yaw> <pitch>", "Change the rotation of a player", true),
    ("spreadplayers", "/spreadplayers <x> <z> <spread> <range> [under <height>] <teams> <targets>", "Spread players around", true),
    ("clone", "/clone <begin> <end> <destination> [replace|masked|filtered <filter>] [normal|force|move]", "Copy blocks", true),
    ("function", "/function <name>", "Run a function", true),
    ("schedule", "/schedule function <name> <time>", "Schedule a function", true),
    ("reload", "/reload", "Reload data", true),
    ("datapack", "/datapack list", "Manage data packs", true),
    ("waypoint", "/waypoint list | modify <waypoint> color|style ...", "Manage waypoints", true),
    ("dialog", "/dialog show <targets> <dialog> | clear <targets>", "Show or clear dialogs", true),
    ("posteffect", "/posteffect add|clear|list|remove ...", "Manage post-processing effects", true),
    ("fetchprofile", "/fetchprofile name|id|entity ...", "Fetch a player profile", true),
    ("test", "/test run|runthese|runthat|clearall|create ...", "Run game tests", true),
    ("compute", "/compute default|block|entity ... float|integer <provider>", "Compute a number provider", true),
}
