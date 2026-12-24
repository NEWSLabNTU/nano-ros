/* The start/stop entry shape: what a host process links against.
 *
 * An image whose system.toml states `[image.<id>] entry_shape = "start-stop"`
 * is built as a staticlib with no `main`. `nros::main!` exports the two
 * functions below from it; the host process owns `main`, its exit and its
 * signals, and calls only these. nano-ros runs every sched task of the image
 * on a thread it spawns, at the priority the image declares, between the two
 * calls: the host never spins it. The locator, domain and every other deploy
 * fact come from the image's system.toml (the environment overrides them as on
 * any Linux image), so neither call takes an argument.
 *
 * The contract:
 *
 *  - Call nros_app_stop() only after nros_app_start() has returned. A stop that
 *    races a start still in progress does nothing.
 *  - One start per process. A second nros_app_start(), after a stop or a failed
 *    start included, returns -2 and starts nothing.
 *  - nros_app_start() returns 0 once every sched task is running; -1 when the
 *    image did not start (the reason is printed; nothing is left running and
 *    the session is closed), including when it panicked; -2 as above.
 *  - nros_app_stop() signals every sched task, joins its thread and closes the
 *    session, and returns once nothing of the image runs. With nothing running
 *    (never started, start failed, already stopped) it does nothing.
 *  - Neither call lets a panic unwind into the host: it is printed instead.
 *  - The image installs no signal handler and never exits the process.
 *
 * Where this header lives: beside the entry shape's board trait
 * (`nros_platform::StartStopBoardEntry`), because the contract belongs to the
 * shape, and every board that boots it exports the same two functions with
 * the same meaning. It is not part of nros-c: these symbols are exported by
 * the image's generated entry (`nros::main!`), not by the nros-c library,
 * whose header is generated from Rust. The Rust side states the same
 * signatures and codes once (`AppStartFn`, `AppStopFn`, `APP_START_FAILED`,
 * `APP_ALREADY_STARTED` in `nros_platform`); the generated entry is checked
 * against those types, and a test in nros-platform checks this header against
 * them.
 */
#ifndef NROS_APP_START_STOP_H
#define NROS_APP_START_STOP_H

#ifdef __cplusplus
extern "C" {
#endif

/* nros_app_start(): the image did not start. */
#define NROS_APP_START_FAILED (-1)
/* nros_app_start(): this process already started the image once. */
#define NROS_APP_ALREADY_STARTED (-2)

/* Start the image. 0: running; NROS_APP_START_FAILED; NROS_APP_ALREADY_STARTED. */
int nros_app_start(void);

/* Stop the image and close its session. A no-op when nothing runs. */
void nros_app_stop(void);

#ifdef __cplusplus
}
#endif

#endif /* NROS_APP_START_STOP_H */
