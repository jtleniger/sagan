# sagan

sagan is a server-rendered web application. Pages are Tera templates in
`assets/views/`, styled with Tailwind from a CDN. Authentication uses a JWT in an
HttpOnly cookie that the login page sets.

## Logging in

```sh
cargo loco start   # migrate happens on boot; migrate by hand with `cargo loco db migrate`
```

Migrations run on boot. To migrate by hand, run `cargo loco db migrate`.

Open <http://localhost:5150/>. The application redirects you to `/login`. The
`seed_default_user` migration creates the admin row, so a fresh database is
enough to sign in:

|Field|Value|
|---|---|
|Email|`admin@example.com`|
|Password|`admin`|


## Hardware

The Raspberry Pi subsystems live behind the traits in `src/hardware/`. They are an
on/off case fan on GPIO17 (active-high low-side transistor, no PWM), the SoC
temperature input, an I2C BME280, and the camera. Every host gets a bundle at boot.
The `settings.hardware.driver` value in `config/<env>.yaml` selects the bundle:

|Value|Meaning|
|---|---|
|`auto` (default)|The Pi drivers on a build that has them, the mock everywhere else|
|`mock`|The mock on any host, including a Pi whose hardware is being serviced|
|`pi`|The Pi drivers, or a boot error in a build that has none|

The mock is compiled for every host. Laptops and CI run the mock. A Linux build
for aarch64 or arm (the Pi targets in `scripts/deploy.sh`) has the Pi camera
driver in `src/hardware/pi.rs`, the GPIO fan driver in `pi_fan.rs` (using the
`gpiocdev` character-device crate), and the sysfs SoC temperature reader in
`pi_temp.rs`. The environment sensor driver is not written yet, so the BME280
stays on the mock in the Pi bundle. If a build has no Pi drivers, `driver: pi`
fails the boot instead of silently driving nothing.

The fan controller lives in `src/fan.rs`. It reads the SoC temperature
(`cpu_thermal temp1` / the CPU thermal zone on a Pi, and a simulated 41.5–53.5 °C
sine on the mock), switches the fan on at or above `turn_on_celsius` (default
50.0 °C), and switches it off at or below `turn_off_celsius` (default 45.0 °C).
Between the thresholds the current state is held, so the fan does not flap.
`settings.hardware.fan` sets the GPIO pin (default 17), thresholds, and poll
interval (default 5 s). `App::before_run` runs one evaluation at startup and keeps
sampling in the server process; this keeps the GPIO line request open for the
life of the controller, which the kernel requires before it guarantees the output
state. Tests exercise the controller but do not spawn the sampling loop.

The Pi camera driver runs the still-capture tool that Raspberry Pi OS ships —
`rpicam-still` on Bookworm and later, falling back to `libcamera-still` and the
legacy `raspistill` — and reports `Unavailable` when no camera answers. It shells
out rather than linking libcamera: the C++ ABI varies across Pi OS releases and
the deploy cross-compiles, while the command-line tool is the supported interface
and already writes the file the `Camera` trait expects. Captures are tuned for an
all-sky view: auto exposure stays on, biased to the `long` profile so a dark
night sky gets longer exposures and lower gain while direct sun still settles,
and white balance is pinned to `daylight` because the sky gives auto white
balance no neutral reference. Captures pass a tuning file derived from
Raspberry Pi's stock IMX708 file: `config/imx708.json` targets the VC4 pipeline
used through Pi 4 (`"target": "bcm2835"`), and `config/imx708-pisp.json` targets
Pi 5's PiSP pipeline (`"target": "pisp"`); the driver picks one from the device
tree's compatible string. Both keep the stock exposure steps through 60 ms at
4x gain, then extend shutter time to 48.8 s before raising gain to the stock
16x ceiling, and raise the low-light auto-exposure target from 0.16 to 0.24
while 1000+ lux targets stay unchanged. `rpicam-still` and `libcamera-still`
captures run with `--zsl` (zero-shutter-lag mode): without it the viewfinder
sets `FrameDurationLimits` to the default 30 fps, and libcamera derives
`maxExposureTime` from that limit, capping auto exposure near 0.5 s even at 16x
gain. ZSL keeps the still stream configured with the viewfinder, leaving the
frame-duration limits open so AGC can use the tuning's multi-second `long`
shutter stages. Captures use the binned `2304x1296` IMX708 mode for better
low-light sensitivity and smaller files, and no autofocus flags are passed
because the all-sky camera has a fixed-focus M12 lens. `-n` hides the preview
window but still runs the tool's settle period before the capture; the default
5 s timeout is checked after each completed frame, so long exposures stretch
settling without slowing daylight captures. The live view uses separate tuning
files, `config/imx708-live.json` and `config/imx708-pisp-live.json`, whose
`long` profiles cap shutter at 1 s so a live poll holds the camera for roughly
the 5 s settle plus one frame rather than tens of seconds; the periodic capture
job uses the full 48.8 s tuning. Legacy `raspistill` gets its equivalent `night`
exposure and `sunny` white balance; it does not take a tuning file.

To probe what the running build has without a browser, run:

```sh
cargo loco task hardware_check            # frames land in target/, override with dir:/tmp
```

The command reads the SoC temperature and BME280, switches the fan on and reads it
back, restores its previous state, and writes one capture. It reports a subsystem
that the host does not have, and the exit status stays 0. The running service owns
the GPIO line while its fan loop is active, so stop the service before probing the
fan with this task on a Pi.

The Hardware card on the `/system` page shows the fan state, SoC temperature,
algorithm, control state, last decision, thresholds, input source (`pi` or
`mock`), and the humidity and pressure from the BME280. It refreshes with the rest
of the live panel.

## Captures and periodic jobs

The `capture` job takes one still image from the camera and writes it to the
capture directory. The capture directory is `settings.capture.dir` in
`config/<env>.yaml`. The default is `captures/`, which is gitignored. A test run
writes `target/test-captures` instead. The camera driver writes the file itself,
the same way the Pi's `libcamera-*` command-line tools do.

The Captures interval on the Configuration page controls when `capture` runs. The
scheduler runs one task, `periodic_work`, once a minute. That task asks each
registered job in `src/jobs/` whether a slot is due. It claims the slot in the
`job_runs` table, runs the work inline in its own child process, and records the
outcome. The stored interval decides whether a slot is due. The YAML cron only
decides how often the task asks the question.

### Where the work runs

Three pieces make up the work, and one of them is configured:

| Piece | What it is | Chosen by |
|---|---|---|
| Scheduler | a clock: at each tick it runs a task as a subprocess | the `scheduler:` block in `config/<env>.yaml` |
| Task (`periodic_work`) | what a tick calls: it decides what is due and runs it | `src/tasks/periodic_work.rs` |
| Jobs (`capture`, …) | the work itself, run inline in that child process | `src/jobs::configured()` |

There is no queue and no worker process. The scheduler's child does the work, and
the outcome is a row in `job_runs` in the app database (`database.uri`). This
design fits one device, one camera, and work that is periodic and not
request-driven. It removes the second SQLite file, the second pool, and the
question "is my worker up?". The cost is that in-flight work does not survive a
restart, and the interval retry is the recovery.

Run exactly one scheduler process. Two scheduler processes would double-claim
slots. The unique `(job, slot_at)` index and the running guard catch same-tick
overlap, but they are a safety net, not a design. `workers.mode` is
`ForegroundBlocking`. That setting is also why the app needs no provider: nothing
is ever enqueued.

```sh
cargo loco start --all                  # one process: server + scheduler
scripts/dev-split.sh                    # two: web;  and scheduler
cargo loco start                        # web only — nothing runs the jobs
cargo loco start --worker --scheduler   # a scheduler, no HTTP server
```

### The Live card

The Live card on the front page shows a view of the camera. It starts paused; the
Resume button starts polling `GET /live` immediately and then every 15 s, htmx
swaps the fragment in, and Pause stops the timer. The card shows the newest frame
from `settings.live.dir`. The default is `/tmp/sagan/live`, which is scratch that
is pruned to the newest 10 frames. A test run writes `target/test-live` instead.
Each poll frames through the same `Camera` trait that the `capture` job uses. It
reuses a frame younger than 10 s instead of capturing again. Two tabs that poll
at once therefore frame once, and the poll interval stays longer than the refresh
window. `GET /live/image` serves the newest frame.

The camera is one device. The capture job runs in the scheduler's child process
(see Where the work runs). The serialization is therefore cross-process: an
`flock` on `/tmp/sagan/camera.lock` (`src/camera_lock.rs`). Every camera user
takes the lock, including a poll, `capture`, and `hardware_check`. A live
capture itself is capped at 1 s exposure (see Hardware), so a poll holds the
lock for at most the settle period plus one frame; a poll that arrives while a
real capture frames can still wait for that capture's full long exposure. The
path is fixed and not configured on purpose. The HTTP server and the scheduler's
child are separate processes. A per-environment path could differ between them
and silently guard nothing.

### The `/jobs` page

The page has two tables. The Periodic jobs table has one row per registered job.
The row shows what the job does, the cadence as configured now, when the job last
ran with its status and age, and when the job is next due. A highlighted row means
that the newest run of the job uses a slot older than the slot due now. The
dispatcher is behind. That is the whole answer to "is it running?" now that the
work is the task.

The Runs table is the `job_runs` history. It shows the newest slot first and
paginates 25 rows to a page. The columns are the job, the status (`running` /
`succeeded` / `failed`), the schedule slot, the start time, the elapsed time, and
the detail. The detail is the filename of the capture or the error. That table is
also the state of the due rule. The newest row per job says when the job last ran.
A `running` row with a fresh `started_at` keeps the next tick off a slow job. A
failed run consumed its slot, so it is not retried until the next slot. History is
kept for 30 days. The prune at the end of each dispatch always keeps the newest
row per job because deleting it would make the job fire on the very next tick.

## Deploy to a Raspberry Pi

`scripts/deploy.sh` builds a release binary on this machine and installs it on a
Raspberry Pi over SSH. The Pi needs SSH and sudo. It does not need Rust or a
compiler.

The script detects the architecture of the Pi. A Pi 3B with 64-bit Raspberry Pi
OS uses `aarch64-unknown-linux-gnu`. The 32-bit system uses
`armv7-unknown-linux-gnueabihf`.

Install `cargo-zigbuild` and Zig on this machine before the first deploy:

```sh
cargo install cargo-zigbuild
# Install Zig from https://ziglang.org/download/ and put `zig` on PATH.
```

Run a deploy with the SSH target:

```sh
./scripts/deploy.sh pi@raspberrypi.local
DEPLOY_HOST=pi@192.168.1.50 ./scripts/deploy.sh
DEPLOY_HOSTNAME=sagan.lan ./scripts/deploy.sh pi@192.168.1.50
```

SSH asks for credentials on the first connection. The script reuses that
connection for the upload and install. `sudo` on the Pi can ask for another
password. `DEPLOY_HOSTNAME` sets the browser host in the generated `HOST`
value. The script uses the host part of the SSH target when `DEPLOY_HOSTNAME`
is unset. `DEPLOY_TARGET` overrides the detected Rust target triple.

The first deploy creates these paths:

|Path|Contents|
|---|---|
|`/opt/sagan/`|The binary, `assets/`, `config/production.yaml`, `config/imx708*.json` (still and live tuning for VC4 and PiSP). Owned by root.|
|`/var/lib/sagan/`|`sagan.sqlite`, `captures/`, and `logs/`. Owned by the `sagan` user.|
|`/etc/sagan/sagan.env`|Generated secrets and runtime values. Owned by `root:sagan`, mode `0640`.|
|`/etc/systemd/system/sagan.service`|Runs the web server and scheduler at boot as the `sagan` user.|

The service runs `/opt/sagan/sagan start --all --environment production`. It
listens on port 5150 by default. The unit grants `sagan` only the
`CAP_NET_BIND_SERVICE` capability, so setting `PORT` below 1024 (for example
`PORT=80`) works without running the service as root. Migrations run at
startup. The service user joins the `video`, `render`, `i2c`, `gpio`, `spi`,
and `dialout` groups when those groups exist on the Pi.

Each deploy replaces the binary, templates, and production configuration. It
keeps the database, captures, logs, and `sagan.env`. The script prints the
service status and the last log lines when the health check fails.

To change a runtime value, edit `/etc/sagan/sagan.env` on the Pi and run the
deploy again. Read the service journal with `journalctl -u sagan -f`.

## Local checks

The checks that used to run in CI are Cargo aliases in `.cargo/config.toml`:

```sh
cargo style        # cargo fmt --all -- --check
cargo lint         # clippy with pedantic, nursery, and -D warnings
cargo test-all     # cargo test --all-features --all
./scripts/check.sh # style, then clippy, then test
```

`cargo lint` is not named `clippy` because Cargo rejects aliases that shadow
built-in commands.

## Templates

Pages live in `assets/views/` and extend the shell in
`assets/views/layouts/app.html`. The layout chain, the context that each page
must pass, static files, i18n, and the recipe to add a new page are all in
[docs/templates.md](docs/templates.md).
