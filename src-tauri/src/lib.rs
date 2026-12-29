// The dictation pipeline is cross-platform: each native module (`hotkey_tap`,
// `pasteboard`, `paste_key`, `focus`, `overlay`) carries a macOS arm and a
// Windows arm behind `#[cfg]`, exposing the same public API so the orchestration
// modules (`app_state`, `injector`) need no platform branches. See
// `docs/WINDOWS.md` for what is implemented vs stubbed on Windows.
pub mod agent_chat;
pub mod app_state;
pub mod ask;
mod assistant;
pub mod audio;
pub mod auth;
pub mod db;
pub mod db_key;
pub mod entitlements;
pub mod factory_runs;
pub mod factory_tasks;
pub mod factory_terminals;
mod first_run;
pub mod focus;
pub mod hotkey_tap;
pub mod injector;
pub mod insights;
pub mod invite;
pub mod keep_awake;
pub mod local_agents;
pub mod local_ipc;
pub mod mcp_stdio;
pub mod model_fetch;
mod model_hash;
pub mod model_progress;
pub mod notices;
pub mod overlay;
pub mod paste_key;
pub mod pasteboard;
pub mod polish;
pub mod settings;
pub mod speak;
pub mod stt;
pub mod terminal;
pub mod tray;
pub mod updater;
pub mod windows;
#[cfg(all(test, target_os = "windows"))]
mod windows_factory_ci_fixture;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::{Listener, Manager};

    let builder = tauri::Builder::default()
        // Single-instance guard MUST be the first plugin registered (per the
        // plugin's docs). Keebye is a no-dock menu-bar app with no main window,
        // so a second launch can't be redirected to an existing window — instead
        // the plugin makes the second process exit immediately, and this callback
        // (running in the already-live first instance) surfaces the app by opening
        // the window that fits the account. A second launch that only brings the
        // sign-in link opens nothing: `on_open_url` below continues the sign-in.
        // Signature is the plugin's v2 API: `|app, argv, _cwd|`.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if !auth::delivers_link(&argv) {
                auth::reopen(app);
            }
        }))
        .plugin(tauri_plugin_opener::init())
        // keebye://auth/callback carries the sign-in token back from the
        // browser (auth.rs). The scheme itself is declared in tauri.conf.json.
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ));

    // macOS-only plugins: the NSPanel pill overlay and the mic/AX permission
    // plugin. On Windows the pill is a plain non-activating WebviewWindow and the
    // OS grants mic access at capture time, so neither plugin is registered.
    #[cfg(target_os = "macos")]
    let builder = builder
        .plugin(tauri_nspanel::init())
        .plugin(tauri_plugin_macos_permissions::init());

    builder
        .setup(|app| {
            if (app.config().identifier == settings::PREVIEW_ID) != settings::PREVIEW {
                return Err(
                    "The preview profile and bundle identifier must be used together.".into(),
                );
            }
            let handle = app.handle().clone();

            // Sign-in is required for core dictation. Premium capabilities are
            // checked independently at model selection and execution. Loaded from the Keychain synchronously
            // (no network) so the gate is correct before the tap spawns.
            let auth_state = auth::AuthState::new();
            let auth_gate = auth_state.gate();
            app.manage(auth_state);

            app.manage(app_state::launch(&handle, auth_gate));
            app.manage(factory_tasks::TasksState::default());
            app.manage(assistant::Drafts::default());

            // No dock icon on macOS: Keebye lives in the menu bar. Set before the
            // launch finishes so the app never briefly shows in the dock. Windows
            // has no equivalent activation policy; the pill/tray handle visibility.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            tray::create(&handle)?;
            #[cfg(target_os = "macos")]
            tray::ask_in_app_menu(&handle)?;
            overlay::create(&handle)?;
            notices::start(&handle);

            // Show the settings window whenever the tray (or anything else) emits
            // `open-settings`. Creation is deferred off this emit callback rather
            // than hopped to inline: we are already on the main thread here, so an
            // inline `run_on_main_thread` would build the webview with the event
            // loop blocked and can deadlock. See `windows::show_deferred`.
            // Fully-qualified: on the Windows target the extern `windows` crate is
            // in scope, so name the local module explicitly.
            let settings_handle = handle.clone();
            handle.listen("open-settings", move |_event| {
                crate::windows::show_settings_deferred(&settings_handle);
            });

            // Open the dictation-history window on `open-history` (tray, or the
            // button inside Settings). Deferred for the same reason.
            let history_handle = handle.clone();
            handle.listen("open-history", move |_event| {
                crate::windows::show_history_deferred(&history_handle);
            });

            // A hotkey-tap (re)install that failed for lack of Accessibility
            // trust emits `permissions-needed` (app_state). Surface it: reopen
            // the onboarding window as a repair UI instead of leaving the
            // hotkey silently dead. (The launch-time emission fires before
            // this listener registers; auth::start covers that path with the
            // same check.)
            let perms_handle = handle.clone();
            handle.listen("permissions-needed", move |_event| {
                auth::repair_permissions_if_needed(&perms_handle);
            });

            // Show the login window on `open-login` (settings Account card
            // after a sign-out). auth::show_login does the main-thread hop.
            let login_handle = handle.clone();
            handle.listen("open-login", move |_event| {
                auth::show_login(&login_handle);
            });

            // Deliver keebye://auth/callback URLs (browser sign-in round-trip)
            // to the auth module. On macOS these arrive as Apple events; on
            // Windows/Linux the single-instance plugin's deep-link feature
            // forwards them from a second launch.
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let dl_handle = handle.clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        auth::handle_deep_link(&dl_handle, url.as_str());
                    }
                });
            }

            agent_chat::instructions::tidy();

            // Sign-in is required: this decides the launch window (login when
            // signed out, onboarding on an authenticated first run), validates
            // any stored session, and starts the token-refresh loop.
            auth::start(&handle);

            app.manage(updater::UpdateState::default());
            app_state::watch_availability(handle.clone());
            let availability_handle = handle.clone();
            handle.listen("auth-state-changed", move |_| {
                app_state::emit_availability(&availability_handle);
                let state = availability_handle.state::<app_state::AppState>();
                state.prepare_model();
                state.prepare_cleanup(false);
            });
            handle.state::<app_state::AppState>().prepare_model();
            handle.state::<app_state::AppState>().prepare_cleanup(false);
            if !cfg!(debug_assertions) && !settings::PREVIEW {
                let updater_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = updater::check_for_updates(updater_handle).await;
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            windows::open_onboarding,
            windows::open_dashboard,
            windows::open_terminals,
            windows::stage::terminals_entrance,
            windows::stage::terminals_show,
            windows::stage::terminals_settled,
            windows::stage::terminals_leave,
            windows::stage::terminals_left,
            windows::stage::dashboard_ready,
            windows::stage::dashboard_unsent,
            app_state::dictation_availability,
            app_state::resume_dictation,
            app_state::pipeline_snapshot,
            app_state::start_llm_download,
            app_state::llm_model_status,
            updater::update_status,
            updater::check_for_updates,
            updater::install_update,
            app_state::get_settings,
            app_state::settings_problem,
            app_state::preview_correction,
            app_state::validate_custom_hotkey,
            app_state::hotkey_status,
            app_state::set_hotkey_capture,
            first_run::key_lesson,
            first_run::microphone_check,
            first_run::open_system_page,
            #[cfg(target_os = "macos")]
            first_run::typing_page,
            #[cfg(target_os = "macos")]
            first_run::system_languages,
            app_state::set_settings,
            app_state::permissions_ok,
            app_state::permissions_status,
            app_state::request_microphone,
            app_state::request_accessibility,
            #[cfg(target_os = "macos")]
            app_state::insertion_access,
            #[cfg(target_os = "macos")]
            app_state::insertion_check::test_insertion,
            #[cfg(target_os = "macos")]
            app_state::shortcut_access,
            #[cfg(target_os = "macos")]
            app_state::open_input_monitoring,
            app_state::current_frontmost_bundle,
            app_state::set_autostart,
            app_state::get_autostart,
            app_state::start_model_download,
            app_state::verify_speech_model,
            app_state::start_effective_model_download,
            app_state::effective_model_status,
            app_state::model_status,
            app_state::llm_polish_status,
            insights::insights_stats,
            insights::system_profile,
            invite::invite_open,
            model_progress::model_download_status,
            mcp_stdio::agent_tool_path,
            overlay::pill_rises,
            ask::ask_pending,
            ask::question_pending,
            ask::ask_visibility,
            ask::review::ask_review,
            ask::review::ask_resolve_review,
            ask::ask_dismiss,
            assistant::factory_drafts,
            assistant::factory_discard,
            assistant::factory_paste,
            notices::factory_states,
            notices::factory_needs_you,
            notices::notice_card,
            notices::notice_area,
            notices::notice_later,
            notices::notice_open,
            notices::notice_target,
            factory_tasks::tasks_status,
            factory_tasks::tasks_projects,
            factory_tasks::tasks_choose_project,
            factory_tasks::tasks_compose,
            factory_tasks::tasks_start,
            factory_tasks::tasks_list,
            factory_tasks::tasks_respond,
            factory_tasks::tasks_cancel,
            factory_tasks::tasks_pending_draft,
            factory_tasks::tasks_keep_review,
            factory_tasks::tasks_kept_review,
            factory_tasks::tasks_activity,
            factory_tasks::tasks_agents,
            factory_runs::runs_open,
            factory_runs::runs_continue,
            factory_runs::runs_limits,
            factory_runs::runs_remove,
            factory_runs::runs_remove_all,
            factory_terminals::terminals_list,
            factory_terminals::terminals_open,
            factory_terminals::terminals_attach,
            factory_terminals::terminals_input,
            factory_terminals::terminals_resize,
            factory_terminals::terminals_send,
            factory_terminals::terminals_draft,
            factory_terminals::terminals_plan,
            factory_terminals::terminals_restart,
            factory_terminals::terminals_close,
            factory_terminals::terminals_focus,
            factory_terminals::terminals_overview,
            factory_terminals::terminals_projects,
            factory_terminals::terminals_choose_project,
            factory_terminals::terminals_agents,
            agent_chat::agent_setup,
            agent_chat::agent_save,
            agent_chat::agent_choose,
            agent_chat::agent_folders,
            agent_chat::agent_choose_folder,
            agent_chat::agent_chats,
            agent_chat::agent_chat,
            agent_chat::agent_send,
            agent_chat::agent_stop,
            agent_chat::agent_retry,
            agent_chat::agent_options,
            agent_chat::agent_rename,
            agent_chat::agent_delete,
            factory_terminals::agent_sign_in,
            factory_terminals::quit::terminals_quit_question,
            factory_terminals::quit::terminals_quit,
            terminal::supported_targets,
            app_state::history_list,
            app_state::history_stats,
            app_state::history_search,
            app_state::history_delete,
            app_state::history_clear,
            app_state::history_recover_last,
            auth::auth_get_state,
            auth::auth_open_login,
            auth::account_plan_now,
            auth::account_plan_refresh,
            auth::auth_open_site,
            auth::auth_logout,
            auth::auth_cancel_login,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // A visible dictation pill also counts as a visible window.
            // Reopening Keebye must still bring up a usable window.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                auth::reopen(app);
            }
            if let tauri::RunEvent::Exit = event {
                // Before the reset, which takes this for a sign-out.
                agent_chat::close();
                assistant::reset(app);
                factory_terminals::end_all();
                factory_runs::settle();
                if let Some(state) = app.try_state::<app_state::AppState>() {
                    state.shutdown();
                }
            }
        });
}
