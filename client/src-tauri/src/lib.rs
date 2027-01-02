/// One lock for every test that points `FARDER_DATA` somewhere.
///
/// `FARDER_DATA` is a process-global env var and FOUR test groups rewrite it —
/// `book`, `device`, `history` and `commands::voice_settings_tests` — while
/// cargo runs tests in parallel threads of ONE process. Each group was careful
/// to use its own temp directory and three of them took no lock at all, so a
/// test could be reading the directory another test had just repointed. That is
/// a flake that appears roughly once in eight full runs, blames a random test,
/// and reproduces for nobody.
///
/// The poisoned case is taken rather than unwrapped: a panicking test has
/// already failed, and turning that into a cascade of poisoned-lock failures in
/// every other test hides which one broke.
#[cfg(test)]
pub(crate) mod test_env {
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Hold this for as long as the test touches `FARDER_DATA`, `FARDER_DISPLAY_BACKEND`, `FARDER_AUDIO_BACKEND` or `FARDER_MOCK_AUDIO_HZ`.
    pub fn lock() -> MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

mod audio;
mod audio_cpal;
mod book;
mod tenor;
mod bridge;
mod commands;
mod connection;
mod copies;
mod outbox;
mod e2ee_transport;
mod device;
mod default_relay;
mod direct_call;
mod own_letters;
mod display;
mod downloads;
#[cfg(windows)]
mod display_wgc;
mod identity;
mod history;
mod mls_state;
mod opus_codec;
mod state;
mod server_manager;
mod themes;
mod tls;
mod translation;
mod tray;
mod presence;
mod profile_sync;
mod screen_audio;
#[cfg(windows)]
mod screen_audio_wasapi;
mod audio_limit;
mod site_sound;
mod soundboard;
mod autostart;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod screen_audio_pulse;
mod edge_strip;
mod buddy;
mod web_chats;
mod signal;
mod notify_popup;
mod popup_place;
mod phone_files;
mod talk_overlay;
mod screenshare;
mod video_encoder;
#[cfg(windows)]
mod gpu_video;
mod voice;
mod voice_bridge;
mod test_window;
mod updater;
mod account_backup;
mod accounts;
mod window_behavior;

use state::AppState;
use std::sync::Arc;
use tauri::Manager;

/// The app. Lives in the library so the same code is the entry point on desktop
/// (`main.rs` calls it) and on Android/iOS (the attribute below makes it the mobile
/// entry point that Tauri's generated project loads).
#[cfg_attr(any(target_os = "android", target_os = "ios"), tauri::mobile_entry_point)]
pub fn run() {
    // The small process that puts a volume back when Farder is killed (site_sound.rs), and nothing else.
    if site_sound::guard() { return; }
    // Only in the update test's own builds (scripts/release/test-update.ps1): the installer starts the new version
    // itself, without this process's environment, and that copy must not open the person's real data.
    if let Some(dir) = option_env!("FARDER_BUILD_TEST_DATA") {
        std::env::set_var("FARDER_DATA", dir);
        std::env::set_var(test_window::ENV, "second");
    }
    #[cfg(target_os = "linux")]
    linux::prepare();
    accounts::begin();
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("failed to install rustls crypto provider");

    // Capture any farder:// deep link URL passed as a CLI argument (how most
    // desktop OS deep link handlers work — the OS re-launches the app with the
    // URL as argv[1]).
    let deep_link_url: Option<String> = std::env::args()
        .skip(1)
        .find(|a| a.starts_with("farder://"));

    let builder = tauri::Builder::default();
    // ONE Farder per person. With close-to-tray the app is usually already running
    // (hidden) when the shortcut is clicked again; a second copy must hand over to
    // the first, not start beside it. This must be registered BEFORE every other
    // plugin so a second launch exits before it opens anything.
    // Exception: a copy started with FARDER_DATA set is a deliberately separate
    // identity (the way to test with two people on one PC), so it must not be
    // folded into the first.
    #[cfg(any(windows, target_os = "linux"))]
    let builder = if !accounts::one_copy_only() {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            window_behavior::on_second_launch(app, &args);
        }))
    };
    // Self-test only: keeps every window on the second monitor (test_window.rs).
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(test_window::plugin());
    builder
        .manage(Arc::new(AppState::new()))
        .manage(server_manager::ServerProcesses::new())
        .manage(updater::Updates::default())
        .manage(account_backup::Drafts::default())
        .plugin(tauri_plugin_shell::init())
        // Closing the main window hides it to the tray (or quits, per the setting);
        // see window_behavior.rs.
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                voice::keys::window_gone(window.label());
            }
            if window.label() == buddy::BUDDY_LABEL && matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                window_behavior::handle_list_close(window.app_handle());
            }
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    window_behavior::handle_main_close(window, api);
                }
            }
        })
        .setup(move |app| {
            #[cfg(any(target_os = "android", target_os = "ios"))]
            phone_files::clean();
            #[cfg(target_os = "android")]
            if let Some(w) = app.get_webview_window("main") { phone_files::sound_ready(&w); }
            #[cfg(target_os = "linux")]
            if accounts::one_copy_only() && !linux::first_copy() {
                eprintln!("Farder is already running.");
                std::process::exit(0);
            }
            #[cfg(target_os = "linux")]
            accounts::make_main(app)?;
            // Pages may read files of `$HOME/.farder` (tauri.conf.json: language files, book pictures). A copy with its own
            // FARDER_DATA keeps them elsewhere and needs the same, or it can neither translate nor show them.
            if std::env::var_os("FARDER_DATA").is_some() {
                if let Err(e) = app.asset_protocol_scope().allow_directory(commands::shared_data_dir(), true) {
                    eprintln!("[data] pages cannot read the data folder: {e}");
                }
            }
            // Voice controller is a single global (one active call at a time).
            // Constructed here because it needs an AppHandle for event emission.
            let voice_controller = Arc::new(voice::VoiceController::new(app.handle().clone()));
            tauri::async_runtime::spawn(voice::keys::run(voice_controller.clone()));
            tauri::async_runtime::spawn(voice_controller.clone().watch_devices());
            tauri::async_runtime::spawn(voice::watch_talking(voice_controller.clone()));
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            tauri::async_runtime::spawn(talk_overlay::run(app.handle().clone(), voice_controller.clone()));
            app.manage(voice_controller);

            if let Some(url) = deep_link_url {
                // Emit after a short delay so the frontend has time to mount
                // its event listener before the event fires.
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    let _ = tauri::Emitter::emit(&app_handle, "deep-link", url);
                });
            }

            // Tells the servers what this person does (if they share that) and whether they are away or busy.
            tauri::async_runtime::spawn(presence::run(app.handle().clone(), app.state::<Arc<AppState>>().inner().clone()));
            // The saved master volume + loudness ceiling, in force before any call.
            commands::apply_saved_audio_limits();
            // The same for a call in the window of another service.
            site_sound::start(app.handle());
            // The skinned notification window, built hidden so its page is loaded
            // before the first message arrives.
            // Only when the person wants the themed pop-up: the window is a whole
            // extra browser process, so "system" and "off" never pay for it.
            if commands::notification_popup_style() == "skinned" {
                if let Err(e) = notify_popup::ensure_window(&app.handle()) {
                    eprintln!("[notify] could not create the pop-up window: {e}");
                }
            }
            // The edge strip, only when the person turned it on.
            if edge_strip::load().enabled {
                if let Err(e) = edge_strip::ensure_window(&app.handle()) {
                    eprintln!("[strip] could not create the strip window: {e}");
                }
            }
            // Discord, when the person turned it on: hidden, so its messages are noticed.
            web_chats::start(app.handle());
            signal::start(app.handle());
            #[cfg(target_os = "linux")]
            let there = linux::tray_library();
            #[cfg(not(target_os = "linux"))]
            let there = true;
            let tray_ok = there && match tray::setup_tray(&app.handle()) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("Failed to setup tray: {}", e);
                    false
                }
            };
            window_behavior::set_tray_available(tray_ok);
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
                updater::start(app.handle());
            }
            // The main window is created hidden (tauri.conf.json) so a start-minimised
            // launch never flashes it. Show it unless we are starting in the tray --
            // which we only do when the tray really exists.
            let args: Vec<String> = std::env::args().collect();
            if !window_behavior::should_start_hidden(window_behavior::start_minimized_setting(), &args, tray_ok) {
                window_behavior::show_main(&app.handle());
            }
            #[cfg(target_os = "linux")]
            if tray_ok {
                // Hidden at sign-in, and the panel may come up after Farder. If none came, the window must not stay hidden.
                let app = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(20));
                    let hidden = app.get_webview_window("main").is_some_and(|w| !w.is_visible().unwrap_or(true));
                    if hidden && !window_behavior::tray_available() { window_behavior::show_main(&app); }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_public_key,
            identity::identity_status,
            history::history_put,
            history::history_page,
            history::history_search,
            history::history_purge_message,
            history::history_purge_before,
            history::history_purge_author,
            history::history_put_notice,
            history::history_notices,
            identity::create_identity,
            identity::unlock_identity,
            identity::migrate_plaintext_identity,
            identity::restore_identity,
            identity::save_recovery_image,
            account_backup::show_recovery_phrase,
            accounts::list_accounts,
            accounts::switch_account,
            account_backup::account_backup_may_ask,
            account_backup::account_backup_status,
            account_backup::account_backup_acknowledge,
            account_backup::account_backup_prepare,
            account_backup::account_backup_save,
            account_backup::account_backup_remove,
            account_backup::account_backup_fetch,
            account_backup::account_backup_restore,
            commands::set_display_name,
            commands::get_display_name,
            commands::set_bio,
            commands::get_bio,
            commands::get_about,
            commands::set_pronouns,
            commands::get_pronouns,
            commands::set_banner,
            commands::get_banner,
            commands::set_profile_color,
            commands::set_profile_effect,
            commands::get_profile_effect,
            commands::get_profile_color,
            commands::save_last_server,
            commands::get_last_server,
            commands::get_saved_servers,
            commands::connect_server,
            commands::disconnect_server,
            commands::list_servers,
            commands::get_server_info,
            commands::get_server_info_v2,
            commands::send_message,
            commands::fetch_history,
            commands::fetch_history_v2,
            commands::subscribe_channels,
            commands::get_members,
            commands::add_reaction,
            commands::remove_reaction,
            commands::create_thread,
            commands::search_messages,
            commands::create_invite,
            commands::get_auto_web_name,
            commands::create_session,
            commands::list_sessions,
            commands::end_session,
            commands::extend_session,
            commands::keep_session_member,
            commands::set_replica,
            copies::get_server_copy,
            copies::set_keep_copy,
            copies::set_copy_open,
            outbox::get_refused_messages,
            outbox::forget_refused_messages,
            copies::save_server_copy_now,
            copies::delete_server_copy,
            copies::list_saved_copies,
            copies::delete_saved_copy,
            commands::run_server_here,
            commands::list_replicas,
            commands::get_fallback_addresses,
            commands::set_fallback_addresses,
            commands::get_connection_route,
            commands::get_moved_host,
            commands::promote_copy,
            commands::get_guest_links,
            commands::set_guest_links,
            commands::create_guest_invite,
            commands::create_channel,
            commands::create_e2ee_channel,
            commands::add_members_to_e2ee_channel,
            commands::publish_own_key_package,
            commands::process_mls_control_events,
            commands::send_sealed_message,
            commands::rekey_e2ee_channel,
            commands::revoke_own_device,
            commands::revoke_member_device,
            commands::reset_e2ee_channel,
            commands::e2ee_channel_leaves,
            commands::submit_message_deleted,
            commands::garble_set,
            commands::garble_clear,
            commands::garble_consent,
            commands::get_garble_state,
            commands::grant_capability,
            commands::revoke_capability,
            commands::get_capabilities,
            commands::recovery_create,
            commands::recovery_status,
            commands::recovery_claim,
            commands::recovery_cancel,
            commands::recovery_rotate,
            commands::recovery_finalize,
            commands::upload_sealed_file,
            commands::upload_sealed_url,
            commands::forward_file,
            commands::download_sealed_file,
            commands::decrypt_sealed_message,
            commands::create_category,
            commands::get_deleted_channels,
            commands::settle_deleted_channel,
            commands::delete_channel,
            commands::delete_category,
            commands::update_channel,
            commands::update_category,
            commands::set_channel_override,
            commands::set_message_hidden,
            commands::list_hidden_messages,
            commands::get_word_filter,
            commands::get_helpers,
            commands::get_levels,
            commands::get_statistics,
            commands::hide_my_level,
            commands::set_helper,
            commands::get_join_questions,
            commands::answer_join_questions,
            commands::get_check,
            commands::pass_check,
            commands::get_join_answers,
            commands::get_card,
            commands::press_card,
            commands::post_card,
            commands::list_tickets,
            commands::make_plan,
            commands::list_plans,
            commands::stop_plan,
            commands::get_message_log,
            commands::list_rules,
            commands::save_rule,
            commands::switch_rule,
            commands::remove_rule,
            commands::list_follows,
            commands::list_forums,
            commands::get_setup,
            commands::save_setup,
            commands::add_setup,
            commands::create_forum,
            commands::set_forum,
            commands::list_posts,
            commands::set_post_closed,
            commands::get_forum,
            commands::get_post,
            commands::change_forum,
            commands::label_post,
            commands::follow_post,
            commands::add_follow,
            commands::remove_follow,
            commands::set_twitch_key,
            commands::get_kept_days,
            commands::set_ticket,
            commands::set_word_filter,
            commands::get_channel_overrides,
            commands::pick_file,
            phone_files::keep_picked_file,
            commands::upload_file,
            commands::download_file,
            commands::fetch_url,
            commands::add_favorite,
            commands::list_favorites,
            commands::remove_favorite,
            commands::open_dm,
            commands::list_dms,
            commands::list_groups,
            commands::create_group,
            commands::change_group,
            commands::group_encrypt,
            commands::group_decrypt,
            commands::block_user,
            commands::unblock_user,
            commands::list_blocked,
            commands::request_deletion,
            commands::cancel_deletion,
            commands::get_deletion_status,
            commands::send_typing,
            commands::edit_message,
            commands::delete_message,
            commands::pin_message,
            commands::unpin_message,
            commands::assign_role,
            commands::remove_role,
            commands::leave_server,
            commands::kick_member,
            commands::report_message,
            commands::list_reports,
            commands::resolve_report,
            commands::ban_member,
            commands::unban_member,
            commands::list_banned,
            commands::timeout_member,
            commands::remove_timeout,
            commands::list_audit_events,
            commands::list_activity_events,
            commands::get_activity_logging,
            commands::set_activity_logging,
            commands::create_role,
            commands::copy_role,
            commands::delete_role,
            commands::add_bot,
            commands::add_custom_bot,
            commands::remove_bot,
            commands::get_bot_poll_interval,
            commands::set_bot_poll_interval,
            commands::add_bot_alert,
            commands::remove_bot_alert,
            commands::list_bot_alerts,
            commands::subscribe_bot,
            commands::unsubscribe_bot,
            commands::list_my_subscriptions,
            commands::relay_webhook_base,
            commands::create_webhook,
            commands::list_webhooks,
            commands::delete_webhook,
            commands::regenerate_webhook_token,
            commands::list_commands,
            commands::add_command,
            commands::delete_command,
            commands::run_command,
            commands::update_role,
            commands::set_avatar,
            commands::get_avatar,
            commands::set_server_avatar,
            commands::get_server_avatar,
            commands::get_profile_status,
            commands::set_profile_status,
            commands::set_server_avatar_override,
            commands::clear_server_avatar_override,
            commands::get_server_avatar_override,
            commands::get_member_profile,
            commands::get_invite_preview,
            commands::get_link_embed,
            commands::get_proxied_media,
            commands::save_temp_audio,
            commands::start_recording,
            commands::stop_recording,
            commands::play_audio_file,
            commands::show_notification,
            window_behavior::set_window_layout,
            edge_strip::get_edge_strip,
            edge_strip::set_edge_strip,
            edge_strip::strip_layout,
            edge_strip::strip_focus,
            edge_strip::strip_open,
            buddy::get_buddy_settings,
            buddy::set_buddy_settings,
            buddy::open_buddy_list,
            buddy::messenger_ready,
            buddy::set_messenger,
            buddy::show_main_window,
            buddy::chat_open,
            web_chats::get_web_chats,
            web_chats::set_web_chats_enabled,
            web_chats::set_web_chats_read,
            web_chats::set_web_chats_show_all,
            web_chats::set_web_chats_recent,
            web_chats::set_web_chats_small,
            web_chats::set_web_person_always,
            web_chats::rename_web_person,
            web_chats::remove_web_person,
            web_chats::web_picture,
            commands::read_icon_picture,
            web_chats::open_web_chat,
            signal::signal_state,
            signal::signal_chats,
            signal::signal_set_enabled,
            signal::signal_link,
            signal::signal_send,
            signal::signal_read,
            signal::signal_unlink,
            notify_popup::notify_layout,
            popup_place::get_popup_place,
            popup_place::set_popup_place,
            popup_place::notify_place_start,
            popup_place::notify_place,
            talk_overlay::get_talk_overlay,
            talk_overlay::set_talk_overlay,
            talk_overlay::talk_layout,
            talk_overlay::talk_place_start,
            talk_overlay::talk_place,
            screenshare::get_video_encoder,
            screenshare::set_video_encoder,
            notify_popup::notify_activate,
            notify_popup::notify_focus,
            commands::get_notification_prefs,
            commands::save_notification_prefs,
            commands::dm_encrypt,
            commands::dm_decrypt,
            commands::join_channel_media,
            commands::leave_channel_media,
            commands::get_media_state,
            commands::join_stream,
            commands::leave_stream,
            commands::enable_track,
            commands::disable_track,
            commands::set_deafen,
            commands::offer_stream_key,
            commands::join_voice,
            commands::leave_voice,
            commands::get_voice_state,
            commands::voice_join,
            commands::voice_leave,
            commands::voice_start_screen_share,
            commands::voice_stop_screen_share,
            commands::voice_share_sound_only,
            commands::allow_own_camera,
            commands::voice_start_camera,
            commands::voice_send_camera,
            commands::voice_stop_camera,
            soundboard::list_sounds,
            soundboard::add_sound,
            soundboard::change_sound,
            soundboard::set_sound_volume,
            soundboard::get_sound,
            soundboard::play_sound,
            soundboard::stop_sound,
            commands::voice_request_keyframe,
            commands::list_display_sources,
            commands::list_audio_output_devices,
            commands::voice_set_mute,
            commands::voice_set_deafen,
            commands::voice_get_state,
            commands::voice_hold_talk,
            commands::voice_typing,
            commands::voice_set_peer_volume,
            commands::voice_set_screen_audio_gain,
            commands::get_data_saver_embeds,
            commands::set_data_saver_embeds,
            commands::get_voice_mode,
            commands::set_voice_mode,
            commands::get_voice_keys,
            commands::set_voice_key,
            commands::get_peer_volumes,
            commands::get_voice_sensitivity,
            commands::set_voice_sensitivity,
            commands::get_sound_cleaning,
            direct_call::get_direct_calls,
            direct_call::set_direct_calls,
            direct_call::start_direct_call,
            own_letters::send_phone_note,
            own_letters::answer_phone_note,
            own_letters::phone_note_answered,
            commands::set_sound_cleaning,
            commands::list_input_devices,
            commands::list_output_devices,
            commands::get_input_device,
            commands::set_input_device,
            commands::get_output_device,
            commands::set_output_device,
            commands::create_local_server,
            commands::stop_local_server,
            commands::get_local_servers,
            commands::list_templates,
            commands::restart_local_servers,
            themes::list_themes,
            themes::load_theme_css,
            themes::get_active_theme,
            themes::set_active_theme,
            themes::fork_theme,
            themes::open_themes_folder,
            themes::save_user_theme,
            themes::add_theme_asset,
            themes::delete_user_theme,
            themes::rename_user_theme,
            themes::get_theme_order,
            themes::set_theme_order,
            book::book_list_items,
            book::book_upload_item,
            book::book_delete_item,
            book::book_rename_item,
            book::book_get_file_for_server,
            book::book_upload_sealed,
            book::book_migrate_legacy_favorites,
            book::book_save_from_url,
            book::book_item_absolute_path,
            tenor::tenor_search,
            tenor::tenor_trending,
            tenor::get_gif_search_settings,
            tenor::set_gif_search_settings,
            translation::get_translation_settings,
            translation::set_translation_settings,
            translation::list_available_pairs,
            translation::download_model,
            translation::list_local_models,
            translation::delete_model,
            translation::get_model_paths,
            screenshare::start_screenshare_preview,
            screenshare::stop_screenshare_preview,
            commands::get_presence_enabled,
            commands::get_audio_limits,
            commands::get_window_behavior,
            updater::get_update_status,
            updater::set_update_mode,
            updater::check_for_updates,
            updater::install_update,
            commands::set_window_behavior,
            commands::set_autostart,
            commands::set_audio_limits,
            commands::set_presence_enabled,
            commands::get_presence_music,
            commands::set_presence_music,
            presence::games::get_games,
            presence::games::set_game,
            presence::games::set_presence_game,
            commands::get_my_status,
            commands::set_my_status,
            commands::get_auto_away,
            commands::auto_away_works,
            commands::set_auto_away,
            commands::submit_event,
            commands::redact_attachment,
            commands::join_log_server,
            commands::approve_member,
            commands::deny_member,
            commands::get_membership_status,
            commands::get_pending_members,
            commands::get_poll,
            commands::vote_poll,
            commands::save_calendar_file,
            commands::vote_poll_for,
            commands::server_version,
            commands::retract_vote,
            commands::close_poll,
            commands::get_giveaway,
            commands::enter_giveaway,
            commands::leave_giveaway,
            commands::cancel_giveaway,
            commands::reroll_giveaway,
            commands::reroll_giveaway_for,
            commands::get_giveaway_more,
            commands::list_active_widgets,
            commands::get_event,
            commands::rsvp_event,
            commands::clear_rsvp,
            commands::cancel_event,
            commands::edit_event,
            commands::list_my_reminders,
            commands::cancel_reminder,
        ])
        .build(accounts::main_apart(test_window::quiet(context())))
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            // Kill all locally-spawned farder-server children when the app exits,
            // so they don't pile up across sessions.
            if let tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit = event {
                let procs = app_handle.state::<server_manager::ServerProcesses>();
                procs.stop_all();
            }
            #[cfg(windows)]
            match event {
                tauri::RunEvent::ExitRequested { code, .. } => EXIT_CODE.store(code.unwrap_or(0), std::sync::atomic::Ordering::Relaxed),
                tauri::RunEvent::Exit => { site_sound::stop(); end_now(app_handle) }
                _ => {}
            }
        });
}

fn context() -> tauri::Context { tauri::generate_context!() }

#[cfg(windows)]
static EXIT_CODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The last thing this process does on Windows. The menu library (muda) frees the colours of a dark menu bar while the
/// process is already being taken down, which crashes it: Windows then logs a crash at every quit once a Discord window
/// was open. So: everything Tauri cleans up itself, then end without that last round.
#[cfg(windows)]
fn end_now(app: &tauri::AppHandle) {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    let code = EXIT_CODE.load(std::sync::atomic::Ordering::Relaxed);
    if code == tauri::RESTART_EXIT_CODE { return; } // Tauri starts the next copy after this event
    app.cleanup_before_exit();
    unsafe { let _ = TerminateProcess(GetCurrentProcess(), code as u32); }
}
