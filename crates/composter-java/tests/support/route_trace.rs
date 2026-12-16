//! Optional route evidence from the loopback client, never from the server.
//! Writes only the first (state, direction, id) observation. No packet bodies,
//! names or addresses. This includes requests deliberately expected to fail.
use composter_java_protocol::packets::{Direction, State};
use std::collections::HashSet;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

type Route = (State, Direction, i32);
type RouteTraceState = Mutex<(File, HashSet<Route>)>;
static TRACE: OnceLock<Option<RouteTraceState>> = OnceLock::new();

pub(super) fn observe(state: State, direction: Direction, id: i32) {
    let Some(writer) = TRACE.get_or_init(|| {
        let path = std::env::var_os("COMPOSTER_JAVA_ROUTE_TRACE")?;
        let file = File::create_new(path).expect("set COMPOSTER_JAVA_ROUTE_TRACE to a new file");
        Some(Mutex::new((file, HashSet::new())))
    }) else {
        return;
    };
    let mut guard = writer.lock().unwrap();
    if guard.1.insert((state, direction, id)) {
        writeln!(guard.0, "{state:?}\t{direction:?}\t{id}").unwrap();
    }
}
