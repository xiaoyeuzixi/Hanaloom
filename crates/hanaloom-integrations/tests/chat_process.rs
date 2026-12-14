use hanaloom_integrations::{
    chat::{ChatOutput, run_process},
    installer,
};
use std::{
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn command(script: &str) -> std::process::Command {
    let node = installer::node_path().expect("进程契约测试需要 Node，与安装器相同");
    let mut command = installer::process(&node);
    command
        .args(["-e", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command
}

#[test]
fn fragmented_events_are_deduplicated_and_connection_info_is_redacted() {
    let mut command = command(
        r#"process.stdin.resume(); process.stdin.on('end',()=>{
      const line=JSON.stringify({type:'item.completed',item:{id:'a',type:'agent_message',text:'你好 fake-secret https://example.invalid'}})+'\n';
      process.stdout.write(line.slice(0,7)); setTimeout(()=>{process.stdout.write(line.slice(7)+line+JSON.stringify({type:'turn.completed'})+'\n');},50);
    });"#,
    );
    let mut replies = Vec::new();
    run_process(
        &mut command,
        "输入",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "fake-secret",
        "https://example.invalid",
        |event| {
            if let ChatOutput::Reply(text) = event {
                replies.push(text);
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(replies.len(), 1);
    assert!(replies[0].contains("你好"));
    assert!(!replies[0].contains("fake-secret") && !replies[0].contains("https://example.invalid"));
}

#[test]
fn completed_turn_still_requires_a_successful_process_exit() {
    let mut command = command(
        r#"process.stdin.resume(); process.stdin.on('end', () => {
          console.log(JSON.stringify({type:'item.completed',item:{id:'a',type:'agent_message',text:'已生成'}}));
          console.log(JSON.stringify({type:'turn.completed'}));
          setTimeout(() => { process.exitCode = 7; }, 100);
        });"#,
    );
    let result = run_process(
        &mut command,
        "输入",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "",
        "",
        |_| Ok(()),
    );
    assert_eq!(result.unwrap_err().code, "agent_exit");
}

#[test]
fn tool_names_replace_launch_status_and_results_keep_the_call_identity() {
    let script = r#"process.stdin.resume(); process.stdin.on('end', () => {
        console.log(JSON.stringify({type:'tool_call',callId:'read-1',name:'Read',arguments:{path:'C:/fixture/notes.md'}}));
        console.log(JSON.stringify({type:'tool_result',callId:'read-1',text:'private output'}));
        console.log(JSON.stringify({type:'final',reason:{kind:'completed'},text:'核对完成'}));
    });"#;
    let mut steps = Vec::new();
    let mut activity = Vec::new();
    run_process(
        &mut command(script),
        "test",
        &AtomicBool::new(false),
        Duration::from_secs(10),
        "",
        "",
        |event| {
            match event {
                ChatOutput::Activity(message) => activity.push(message),
                ChatOutput::Tool(label) => steps.push(label),
                ChatOutput::Step(step) => steps.push(step.label),
                _ => (),
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(activity, ["Agent 已启动，等待模型响应…"]);
    assert_eq!(
        steps,
        [
            "正在调用 Read · notes.md",
            "Read · notes.md · 步骤结束；等待 Agent 下一步…"
        ]
    );
}

#[test]
fn large_tool_events_do_not_interrupt_a_long_final_reply() {
    let script = r#"process.stdin.resume(); process.stdin.on('end', () => {
        const chunk = JSON.stringify({type:'tool_result', text:'x'.repeat(4 * 1024 * 1024)});
        console.log(chunk);
        console.log(chunk);
        const text = '核对'.repeat(100000) + '完成';
        console.log(JSON.stringify({type:'final', reason:{kind:'completed'}, text}));
    });"#;
    let mut replies = Vec::new();
    run_process(
        &mut command(script),
        "测试",
        &AtomicBool::new(false),
        Duration::from_secs(10),
        "",
        "",
        |event| {
            if let ChatOutput::Reply(text) = event {
                replies.push(text);
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(replies.len(), 1);
    assert!(replies[0] == "核对".repeat(100_000) + "完成");
}

#[test]
fn exit_without_completion_and_invalid_json_do_not_report_success() {
    for script in [
        "process.stdin.resume(); process.stdin.on('end',()=>console.log('not-json'))",
        "process.stdin.resume()",
    ] {
        let result = run_process(
            &mut command(script),
            "输入",
            &AtomicBool::new(false),
            Duration::from_secs(5),
            "",
            "",
            |_| Ok(()),
        );
        assert!(result.is_err());
    }
}

#[test]
fn harness_final_requires_completed_reason_and_ignores_truncated_intermediate_text() {
    let mut replies = Vec::new();
    let script = r#"process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'text',text:'partial',truncated:true}));console.log(JSON.stringify({type:'final',reason:{kind:'completed'},text:'complete fake-secret'}));});"#;
    run_process(
        &mut command(script),
        "test",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "fake-secret",
        "",
        |e| {
            if let ChatOutput::Reply(text) = e {
                replies.push(text);
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(replies, ["complete [已隐藏连接信息]"]);
    let failure = script.replace("kind:'completed'", "kind:'error'");
    assert!(
        run_process(
            &mut command(&failure),
            "test",
            &AtomicBool::new(false),
            Duration::from_secs(5),
            "",
            "",
            |_| Ok(())
        )
        .is_err()
    );
}

#[test]
fn cancellation_kills_descendants_and_does_not_wait_for_blocked_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("late.txt");
    let script = r#"const child=require('child_process').spawn(process.execPath,['-e', 'setTimeout(()=>require("fs").writeFileSync(process.argv[1],"late"),1200);setInterval(()=>{},1000)', process.argv[1]],{stdio:'ignore'}); process.stdin.resume(); setInterval(()=>process.stdout.write(JSON.stringify({type:'item.started'})+'\n'),10);"#;
    let mut command = command(script);
    command.arg(&marker);
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&cancelled);
    let began = Instant::now();
    let result = run_process(
        &mut command,
        "输入",
        &cancelled,
        Duration::from_secs(5),
        "",
        "",
        |_| {
            signal.store(true, Ordering::Relaxed);
            Ok(())
        },
    );
    assert_eq!(result.unwrap_err().code, "cancelled");
    assert!(began.elapsed() < Duration::from_secs(3));
    std::thread::sleep(Duration::from_millis(1400));
    assert!(!marker.exists());
}

#[test]
#[cfg(windows)]
fn a_completed_agent_releases_output_held_by_a_descendant() {
    let script = r#"process.stdin.resume(); process.stdin.on('end', () => {
        require('child_process').spawn(process.execPath,['-e','setTimeout(()=>{},8000)'],{stdio:'inherit'}).unref();
        console.log(JSON.stringify({type:'final',reason:{kind:'completed'},text:'交付完成'}));
    });"#;
    let mut replies = Vec::new();
    run_process(
        &mut command(script),
        "测试",
        &AtomicBool::new(false),
        Duration::from_secs(3),
        "",
        "",
        |event| {
            if let ChatOutput::Reply(text) = event {
                replies.push(text);
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(replies, ["交付完成"]);
}

#[test]
fn tool_results_reset_idle_timeout_but_status_heartbeats_do_not() {
    for (kind, succeeds) in [("tool_result", true), ("status", false)] {
        let script = r#"process.stdin.resume(); let count=0;
            const timer=setInterval(()=>{
                console.log(JSON.stringify({type:process.argv[1]}));
                if (++count===6) {
                    clearInterval(timer);
                    console.log(JSON.stringify({type:'final',reason:{kind:'completed'},text:'已交付'}));
                }
            },180);"#;
        let result = run_process(
            command(script).arg(kind),
            "fixture",
            &AtomicBool::new(false),
            Duration::from_millis(750),
            "",
            "",
            |_| Ok(()),
        );
        if succeeds {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err().code, "run_timeout");
        }
    }
}

#[test]
fn timeout_stops_silent_agent_with_open_stderr() {
    let mut process = command("process.stdin.resume();setInterval(()=>{},1000)");
    process.stderr(Stdio::piped());
    let began = Instant::now();
    let result = run_process(
        &mut process,
        "fixture",
        &AtomicBool::new(false),
        Duration::from_millis(150),
        "",
        "",
        |_| Ok(()),
    );
    assert_eq!(result.unwrap_err().code, "run_timeout");
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[test]
fn cli_startup_error_is_visible_before_long_stack_frames() {
    let mut process = command(
        r#"process.stdin.resume();process.stdin.on('end',()=>{process.stderr.write('Error: tool unavailable\n'+'    at Object.apply (file:///private/project/index.js:16:2)\n'.repeat(80));process.exitCode=1;});"#,
    );
    process.stderr(Stdio::piped());
    let failure = run_process(
        &mut process,
        "fixture",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "",
        "",
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(failure.message.contains("tool unavailable"));
    assert!(!failure.message.contains("index.js"));
}

#[test]
fn failure_diagnostics_are_bounded_and_redacted() {
    let mut process = command(
        "process.stdin.resume();process.stdin.on('end',()=>{process.stderr.write('x'.repeat(20000)+' bearer fixture-token https://example.invalid/private sk-fixture-secret');process.exitCode=1;});",
    );
    process.stderr(Stdio::piped());
    let error = run_process(
        &mut process,
        "fixture",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "sk-fixture-secret",
        "https://example.invalid",
        |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(error.code, "agent_exit");
    assert!(error.message.chars().count() < 1100);
    for sensitive in ["fixture-token", "example.invalid", "sk-fixture-secret"] {
        assert!(!error.message.contains(sensitive));
    }
}

#[test]
fn final_protocol_failure_does_not_include_earlier_command_failures() {
    let mut process = command(
        r#"process.stdin.resume();process.stdin.on('end',()=>process.stderr.write('CreateProcess error 206\n',()=>console.log(JSON.stringify({type:'turn.failed',error:{message:'HTTP 422'}}))));"#,
    );
    process.stderr(Stdio::piped());
    let error = run_process(
        &mut process,
        "fixture",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "",
        "",
        |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(error.message, "Agent 调用失败。HTTP 422");
}

#[test]
fn structured_failure_keeps_redacted_connection_diagnostics() {
    let mut process = command(
        "process.stdin.resume();process.stdin.on('end',()=>process.stderr.write('Connection refused https://example.invalid/private bearer fixture-token sk-fixture-secret',()=>console.log(JSON.stringify({type:'turn.failed',error:'request failed'}))));",
    );
    process.stderr(Stdio::piped());
    let error = run_process(
        &mut process,
        "fixture",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "sk-fixture-secret",
        "https://example.invalid",
        |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(error.code, "agent_failed");
    assert!(error.message.contains("request failed"));
    assert!(error.message.contains("Connection refused"));
    for sensitive in ["fixture-token", "example.invalid", "sk-fixture-secret"] {
        assert!(!error.message.contains(sensitive));
    }
}

#[test]
fn native_final_failure_keeps_the_redacted_reason() {
    let mut process = command(
        "process.stdin.resume();process.stdin.on('end',()=>console.log(JSON.stringify({type:'final',reason:{kind:'error',error:{message:'Request timed out at https://example.invalid/v1 using sk-fixture-secret'}},text:'unfinished'})));",
    );
    let error = run_process(
        &mut process,
        "fixture",
        &AtomicBool::new(false),
        Duration::from_secs(5),
        "sk-fixture-secret",
        "https://example.invalid/v1",
        |event| {
            assert!(
                !matches!(event, ChatOutput::Reply(_) | ChatOutput::Preview(_)),
                "失败结束事件不能发布为会话回复"
            );
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "agent_failed");
    assert!(error.message.contains("Request timed out"));
    assert!(
        !error.message.contains("example.invalid") && !error.message.contains("sk-fixture-secret")
    );
}
