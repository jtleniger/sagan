use async_trait::async_trait;
use loco_rs::{
    app::{AppContext, Hooks, Initializer},
    bgworker::Queue,
    boot::{create_app, BootResult, StartMode},
    config::Config,
    controller::AppRoutes,
    db::truncate_table,
    environment::Environment,
    task::Tasks,
    Result,
};
use migration::Migrator;
use std::{path::Path, sync::Arc};

#[allow(unused_imports)]
use crate::{
    controllers,
    hardware::{Hardware, HardwareConfig},
    initializers,
    models::_entities::{app_settings, job_runs, users},
    monitor::SystemMonitor,
    tasks,
};

pub struct App;
#[async_trait]
impl Hooks for App {
    fn app_name() -> &'static str {
        env!("CARGO_CRATE_NAME")
    }

    fn app_version() -> String {
        format!(
            "{} ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("BUILD_SHA")
                .or(option_env!("GITHUB_SHA"))
                .unwrap_or("dev")
        )
    }

    async fn boot(
        mode: StartMode,
        environment: &Environment,
        config: Config,
    ) -> Result<BootResult> {
        create_app::<Self, Migrator>(mode, environment, config).await
    }

    /// Builds the per-process singletons once: the `/system` page's monitor (sysinfo's CPU
    /// usage is a delta between two reads, so every request must share one `System`) and the
    /// hardware bundle (a fan, I2C bus and camera are one-per-process resources).
    async fn after_context(ctx: AppContext) -> Result<AppContext> {
        ctx.shared_store.insert(Arc::new(SystemMonitor::new()));
        ctx.shared_store.insert(Arc::new(Hardware::from_config(
            &HardwareConfig::from_context(&ctx.config)?,
        )?));
        Ok(ctx)
    }

    /// Runs the fan controller once at startup, then keeps it sampling in the server process.
    ///
    /// The loop lives here, not in a scheduler child: a GPIO character-device request must stay
    /// open for as long as the fan is controlled, and scheduler ticks are separate short-lived
    /// processes. `cargo loco task` paths call `after_context` but not `before_run`, so a probe
    /// or periodic job never starts a second controller. Tests tick once but do not spawn a
    /// background loop.
    async fn before_run(ctx: &AppContext) -> Result<()> {
        let hardware = Hardware::of(ctx)?;

        if let Err(err) = hardware.tick_fan().await {
            tracing::warn!(error = %err, "initial fan control tick failed");
        }

        if matches!(ctx.environment, Environment::Test) {
            return Ok(());
        }

        let hardware = Arc::clone(&hardware);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(hardware.fan_poll_interval());
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // The first interval tick fires immediately; the startup tick above already ran.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                if let Err(err) = hardware.tick_fan().await {
                    tracing::warn!(error = %err, "fan control tick failed");
                }
            }
        });

        Ok(())
    }

    async fn initializers(_ctx: &AppContext) -> Result<Vec<Box<dyn Initializer>>> {
        Ok(vec![Box::new(
            initializers::view_engine::ViewEngineInitializer,
        )])
    }

    fn routes(_ctx: &AppContext) -> AppRoutes {
        AppRoutes::with_default_routes() // controller routes below
            .add_route(controllers::backups::routes())
            .add_route(controllers::captures::routes())
            .add_route(controllers::system::routes())
            .add_route(controllers::logs::routes())
            .add_route(controllers::jobs::routes())
            .add_route(controllers::dashboard::routes())
            .add_route(controllers::auth::routes())
            .add_route(controllers::configuration::routes())
    }

    /// Required by the `Hooks` trait, but this app registers no workers: periodic work runs
    /// inline in the scheduled task (`crate::tasks::periodic_work`), so there is no queue for a
    /// worker to drain.
    async fn connect_workers(_ctx: &AppContext, _queue: &Queue) -> Result<()> {
        Ok(())
    }

    fn register_tasks(tasks: &mut Tasks) {
        tasks.register(tasks::hardware_check::HardwareCheck);
        tasks.register(tasks::periodic_work::PeriodicWork);
        // tasks-inject (do not remove)
    }
    async fn truncate(ctx: &AppContext) -> Result<()> {
        truncate_table(&ctx.db, users::Entity).await?;
        truncate_table(&ctx.db, app_settings::Entity).await?;
        truncate_table(&ctx.db, job_runs::Entity).await?;
        Ok(())
    }
    async fn seed(_ctx: &AppContext, _base: &Path) -> Result<()> {
        // seed data lives in migration/src/m20260926_000002_seed_default_user.rs
        Ok(())
    }
}
