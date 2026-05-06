//! Regression coverage for Desktop-style background resume/unsubscribe cycles.
//!
//! The app-server contract is that terminal loaded threads remain terminal across repeated
//! read/resume/unsubscribe requests from another connection. If this contract holds while Desktop
//! still loops, the remaining fix belongs in the Desktop resume/stream ownership state rather than
//! in app-server lifecycle handling.

use anyhow::Context;
use anyhow::Result;
use app_test_support::create_mock_responses_server_repeating_assistant;
use app_test_support::create_mock_responses_server_sequence_unchecked;
use app_test_support::create_shell_command_sse_response;
use app_test_support::to_response;
use codex_app_server_protocol::JSONRPCResponse;
use codex_app_server_protocol::Thread;
use codex_app_server_protocol::ThreadReadParams;
use codex_app_server_protocol::ThreadReadResponse;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::ThreadStatus;
use codex_app_server_protocol::ThreadUnsubscribeParams;
use codex_app_server_protocol::ThreadUnsubscribeResponse;
use codex_app_server_protocol::ThreadUnsubscribeStatus;
use codex_app_server_protocol::TurnCompletedNotification;
use codex_app_server_protocol::TurnInterruptParams;
use codex_app_server_protocol::TurnInterruptResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use core_test_support::responses;
use pretty_assertions::assert_eq;
use std::net::SocketAddr;
use tempfile::TempDir;
use tokio::process::Child;
use tokio::time::timeout;

use super::connection_handling_websocket::DEFAULT_READ_TIMEOUT;
use super::connection_handling_websocket::WsClient;
use super::connection_handling_websocket::connect_websocket;
use super::connection_handling_websocket::create_config_toml;
use super::connection_handling_websocket::read_notification_for_method;
use super::connection_handling_websocket::read_response_for_id;
use super::connection_handling_websocket::send_initialize_request;
use super::connection_handling_websocket::send_request;
use super::connection_handling_websocket::spawn_websocket_server;

#[tokio::test]
async fn thread_resume_five_completed_threads_stay_idle_after_unsubscribe_cycles() -> Result<()> {
    let server = create_mock_responses_server_repeating_assistant("ok").await;
    let codex_home = TempDir::new()?;
    create_config_toml(codex_home.path(), &server.uri(), "never")?;

    let (mut process, bind_addr) = spawn_websocket_server(codex_home.path()).await?;

    let mut owner = connect_initialized(bind_addr, /*id*/ 1, "thread_owner").await?;
    let terminal_threads =
        start_completed_threads(&mut owner, /*first_id*/ 2, /*count*/ 5).await?;
    wait_for_responses_request_count(&server, /*expected_count*/ 5).await?;

    let mut background = connect_initialized(bind_addr, /*id*/ 20, "background_automation").await?;
    for (thread_id, turn_id) in terminal_threads {
        assert_terminal_read_resume_unsubscribe_cycles(
            &mut background,
            &thread_id,
            &turn_id,
            ThreadStatus::Idle,
            TurnStatusExpectation::Exact(TurnStatus::Completed),
        )
        .await?;
    }

    assert_responses_request_count_remains(&server, /*expected_count*/ 5).await?;

    stop_process(&mut process).await?;
    Ok(())
}

#[tokio::test]
async fn thread_resume_interrupted_thread_stays_idle_after_thread_unsubscribe_cycles() -> Result<()>
{
    #[cfg(target_os = "windows")]
    let shell_command = vec![
        "powershell".to_string(),
        "-Command".to_string(),
        "Start-Sleep -Seconds 10".to_string(),
    ];
    #[cfg(not(target_os = "windows"))]
    let shell_command = vec!["sleep".to_string(), "10".to_string()];

    let server =
        create_mock_responses_server_sequence_unchecked(vec![create_shell_command_sse_response(
            shell_command,
            /*cwd*/ None,
            Some(10_000),
            "call_sleep",
        )?])
        .await;
    let codex_home = TempDir::new()?;
    create_config_toml(codex_home.path(), &server.uri(), "never")?;

    let (mut process, bind_addr) = spawn_websocket_server(codex_home.path()).await?;

    let mut owner = connect_initialized(bind_addr, /*id*/ 1, "thread_owner").await?;

    let thread_id = start_thread(&mut owner, /*id*/ 2).await?;
    let turn_id = start_tiny_turn(&mut owner, /*id*/ 3, &thread_id, "run sleep").await?;
    timeout(
        DEFAULT_READ_TIMEOUT,
        read_notification_for_method(&mut owner, "turn/started"),
    )
    .await??;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    interrupt_turn(&mut owner, /*id*/ 4, &thread_id, &turn_id).await?;
    let completed_notif = timeout(
        DEFAULT_READ_TIMEOUT,
        read_notification_for_method(&mut owner, "turn/completed"),
    )
    .await??;
    let completed: TurnCompletedNotification = serde_json::from_value(
        completed_notif
            .params
            .expect("turn/completed params must be present"),
    )?;
    assert_eq!(completed.turn.status, TurnStatus::Interrupted);
    wait_for_responses_request_count(&server, /*expected_count*/ 1).await?;

    let mut background = connect_initialized(bind_addr, /*id*/ 10, "background_automation").await?;

    assert_terminal_read_resume_unsubscribe_cycles(
        &mut background,
        &thread_id,
        &turn_id,
        ThreadStatus::Idle,
        TurnStatusExpectation::Exact(TurnStatus::Interrupted),
    )
    .await?;

    assert_responses_request_count_remains(&server, /*expected_count*/ 1).await?;

    stop_process(&mut process).await?;
    Ok(())
}

#[tokio::test]
async fn thread_resume_system_error_after_thread_unsubscribe_cycles() -> Result<()> {
    let server = responses::start_mock_server().await;
    let _response_mock = responses::mount_sse_once(
        &server,
        responses::sse_failed("resp-1", "server_error", "simulated failure"),
    )
    .await;
    let codex_home = TempDir::new()?;
    create_config_toml(codex_home.path(), &server.uri(), "never")?;

    let (mut process, bind_addr) = spawn_websocket_server(codex_home.path()).await?;

    let mut owner = connect_initialized(bind_addr, /*id*/ 1, "thread_owner").await?;

    let thread_id = start_thread(&mut owner, /*id*/ 2).await?;
    let turn_id = start_tiny_turn_and_wait(
        &mut owner,
        /*id*/ 3,
        &thread_id,
        "fail this turn",
        "error",
    )
    .await?;
    wait_for_responses_request_count(&server, /*expected_count*/ 1).await?;

    let mut background = connect_initialized(bind_addr, /*id*/ 10, "background_automation").await?;

    assert_terminal_read_resume_unsubscribe_cycles(
        &mut background,
        &thread_id,
        &turn_id,
        ThreadStatus::SystemError,
        TurnStatusExpectation::AnyTerminal,
    )
    .await?;

    assert_responses_request_count_remains(&server, /*expected_count*/ 1).await?;

    stop_process(&mut process).await?;
    Ok(())
}

async fn connect_initialized(
    bind_addr: SocketAddr,
    id: i64,
    client_name: &str,
) -> Result<WsClient> {
    let mut stream = connect_websocket(bind_addr).await?;
    send_initialize_request(&mut stream, id, client_name).await?;
    read_response_for_id(&mut stream, id).await?;
    Ok(stream)
}

async fn stop_process(process: &mut Child) -> Result<()> {
    process
        .kill()
        .await
        .context("failed to stop websocket app-server process")
}

async fn start_thread(stream: &mut WsClient, id: i64) -> Result<String> {
    send_request(
        stream,
        "thread/start",
        id,
        Some(serde_json::to_value(ThreadStartParams {
            model: Some("mock-model".to_string()),
            ..Default::default()
        })?),
    )
    .await?;
    let response = read_response_for_id(stream, id).await?;
    let ThreadStartResponse { thread, .. } = to_response::<ThreadStartResponse>(response)?;
    Ok(thread.id)
}

async fn start_completed_threads(
    stream: &mut WsClient,
    first_id: i64,
    count: usize,
) -> Result<Vec<(String, String)>> {
    let mut request_id = first_id;
    let mut terminal_threads = Vec::with_capacity(count);
    for _ in 0..count {
        let thread_id = start_thread(stream, request_id).await?;
        request_id += 1;
        let turn_id =
            start_tiny_turn_and_wait(stream, request_id, &thread_id, "say ok", "turn/completed")
                .await?;
        request_id += 1;
        terminal_threads.push((thread_id, turn_id));
    }
    Ok(terminal_threads)
}

async fn start_tiny_turn_and_wait(
    stream: &mut WsClient,
    id: i64,
    thread_id: &str,
    prompt: &str,
    terminal_notification_method: &str,
) -> Result<String> {
    let turn_id = start_tiny_turn(stream, id, thread_id, prompt).await?;
    timeout(
        DEFAULT_READ_TIMEOUT,
        read_notification_for_method(stream, terminal_notification_method),
    )
    .await??;
    Ok(turn_id)
}

async fn start_tiny_turn(
    stream: &mut WsClient,
    id: i64,
    thread_id: &str,
    prompt: &str,
) -> Result<String> {
    send_request(
        stream,
        "turn/start",
        id,
        Some(serde_json::to_value(TurnStartParams {
            thread_id: thread_id.to_string(),
            input: vec![UserInput::Text {
                text: prompt.to_string(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })?),
    )
    .await?;
    let response: JSONRPCResponse = read_response_for_id(stream, id).await?;
    let TurnStartResponse { turn } = to_response::<TurnStartResponse>(response)?;
    Ok(turn.id)
}

async fn interrupt_turn(
    stream: &mut WsClient,
    id: i64,
    thread_id: &str,
    turn_id: &str,
) -> Result<()> {
    send_request(
        stream,
        "turn/interrupt",
        id,
        Some(serde_json::to_value(TurnInterruptParams {
            thread_id: thread_id.to_string(),
            turn_id: turn_id.to_string(),
        })?),
    )
    .await?;
    let response = read_response_for_id(stream, id).await?;
    let _: TurnInterruptResponse = to_response::<TurnInterruptResponse>(response)?;
    Ok(())
}

async fn read_thread(stream: &mut WsClient, id: i64, thread_id: &str) -> Result<Thread> {
    send_request(
        stream,
        "thread/read",
        id,
        Some(serde_json::to_value(ThreadReadParams {
            thread_id: thread_id.to_string(),
            include_turns: true,
        })?),
    )
    .await?;
    let response = read_response_for_id(stream, id).await?;
    let ThreadReadResponse { thread } = to_response::<ThreadReadResponse>(response)?;
    Ok(thread)
}

async fn resume_thread(stream: &mut WsClient, id: i64, thread_id: &str) -> Result<Thread> {
    send_request(
        stream,
        "thread/resume",
        id,
        Some(serde_json::to_value(ThreadResumeParams {
            thread_id: thread_id.to_string(),
            ..Default::default()
        })?),
    )
    .await?;
    let response = read_response_for_id(stream, id).await?;
    let ThreadResumeResponse { thread, .. } = to_response::<ThreadResumeResponse>(response)?;
    Ok(thread)
}

async fn unsubscribe_thread(
    stream: &mut WsClient,
    id: i64,
    thread_id: &str,
) -> Result<ThreadUnsubscribeResponse> {
    send_request(
        stream,
        "thread/unsubscribe",
        id,
        Some(serde_json::to_value(ThreadUnsubscribeParams {
            thread_id: thread_id.to_string(),
        })?),
    )
    .await?;
    let response = read_response_for_id(stream, id).await?;
    to_response::<ThreadUnsubscribeResponse>(response)
}

async fn assert_terminal_read_resume_unsubscribe_cycles(
    stream: &mut WsClient,
    thread_id: &str,
    turn_id: &str,
    expected_thread_status: ThreadStatus,
    expected_turn_status: TurnStatusExpectation,
) -> Result<()> {
    let mut request_id = 11;
    for _ in 0..5 {
        let read_thread = read_thread(stream, request_id, thread_id).await?;
        assert_thread_with_terminal_turn(
            &read_thread,
            thread_id,
            turn_id,
            expected_thread_status.clone(),
            expected_turn_status.clone(),
        );
        request_id += 1;

        let resumed_thread = resume_thread(stream, request_id, thread_id).await?;
        assert_thread_with_terminal_turn(
            &resumed_thread,
            thread_id,
            turn_id,
            expected_thread_status.clone(),
            expected_turn_status.clone(),
        );
        request_id += 1;

        let unsubscribe = unsubscribe_thread(stream, request_id, thread_id).await?;
        assert_eq!(unsubscribe.status, ThreadUnsubscribeStatus::Unsubscribed);
        request_id += 1;
    }

    let final_unsubscribe = unsubscribe_thread(stream, request_id, thread_id).await?;
    assert_eq!(
        final_unsubscribe.status,
        ThreadUnsubscribeStatus::NotSubscribed
    );
    Ok(())
}

fn assert_thread_with_terminal_turn(
    thread: &Thread,
    thread_id: &str,
    turn_id: &str,
    expected_thread_status: ThreadStatus,
    expected_turn_status: TurnStatusExpectation,
) {
    assert_eq!(thread.id, thread_id);
    assert_eq!(thread.status, expected_thread_status);
    assert_eq!(thread.turns.len(), 1);
    assert_eq!(thread.turns[0].id, turn_id);
    match expected_turn_status {
        TurnStatusExpectation::Exact(expected) => assert_eq!(thread.turns[0].status, expected),
        TurnStatusExpectation::AnyTerminal => {
            let status = &thread.turns[0].status;
            assert!(
                matches!(status, TurnStatus::Completed | TurnStatus::Failed),
                "expected terminal turn status, got {status:?}"
            );
        }
    }
    assert!(
        thread
            .turns
            .iter()
            .all(|turn| turn.status != TurnStatus::InProgress),
        "terminal thread must not return an in-progress turn snapshot"
    );
}

#[derive(Clone)]
enum TurnStatusExpectation {
    Exact(TurnStatus),
    AnyTerminal,
}

async fn wait_for_responses_request_count(
    server: &wiremock::MockServer,
    expected_count: usize,
) -> Result<()> {
    timeout(DEFAULT_READ_TIMEOUT, async {
        loop {
            let count = responses_request_count(server).await?;
            if count == expected_count {
                return Ok::<(), anyhow::Error>(());
            }
            if count > expected_count {
                anyhow::bail!("expected exactly {expected_count} /responses requests, got {count}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await??;
    Ok(())
}

async fn assert_responses_request_count(
    server: &wiremock::MockServer,
    expected_count: usize,
) -> Result<()> {
    let count = responses_request_count(server).await?;
    assert_eq!(count, expected_count);
    Ok(())
}

async fn assert_responses_request_count_remains(
    server: &wiremock::MockServer,
    expected_count: usize,
) -> Result<()> {
    assert_responses_request_count(server, expected_count).await?;
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert_responses_request_count(server, expected_count).await?;
    Ok(())
}

async fn responses_request_count(server: &wiremock::MockServer) -> Result<usize> {
    let Some(requests) = server.received_requests().await else {
        anyhow::bail!("wiremock did not record requests");
    };
    Ok(requests
        .iter()
        .filter(|request| request.method == "POST" && request.url.path().ends_with("/responses"))
        .count())
}
