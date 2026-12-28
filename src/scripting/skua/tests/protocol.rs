use super::*;

#[test]
fn v1_calls_dialogs_and_notifications_reach_the_session() {
    let (ours, mut runner) = UnixStream::pair().unwrap();
    runner
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    let (sent, player) = mpsc::channel();
    harness.session.channels.player = Rc::new(move |message| sent.send(message).unwrap());
    let (sent, dialogs) = mpsc::channel();
    harness.session.channels.dialogs = Rc::new(move |message| sent.send(message).unwrap());
    let v1 = protocol();
    let receive = |name: &str| {
        let frame = serde_json::from_value(v1[name].clone()).unwrap();
        harness.session.handle(frame)
    };
    assert_eq!(receive("call"), None);
    let ToPlayer::Call(call) = player.try_recv().unwrap() else {
        panic!("expected a player call");
    };
    assert_eq!(
        (call.run, call.id),
        (calls::ScriptRun::Skua(RunId(7)), CallId(3))
    );
    assert_eq!(
        call.request,
        calls::ScriptRequest::Skua(Request::Call {
            function: "flash.getGameObject".into(),
            args: vec![json!("world.strFrame")],
        })
    );
    assert_eq!(receive("cancel"), None);
    assert!(matches!(
        player.try_recv(),
        Ok(ToPlayer::Cancel { run, id }) if run == call.run.id() && id == call.id
    ));
    assert!(matches!(
        dialogs.try_recv(),
        Ok(ToDialogs::Close(id)) if id == call.id
    ));
    assert_eq!(receive("ask"), None);
    let ToDialogs::Open(dialog) = dialogs.try_recv().unwrap() else {
        panic!("expected a dialog");
    };
    assert_eq!(
        dialog.request,
        dialog::Request::Confirm {
            message: "Continue?".into(),
            title: Some("Trip".into()),
            confirm: Some("Yes".into()),
            cancel: Some("No".into()),
        }
    );
    dialog.accept("");
    let Ok(Command::Reply { id, reply }) = harness.commands.try_recv() else {
        panic!("expected the dialog answer");
    };
    harness.session.reply(id, reply);
    assert_eq!(next(&mut runner), v1["answer"]);
    assert_eq!(receive("warning"), None);
    assert_eq!(harness.logs.try_recv().unwrap(), v1["warning"]["text"]);
    assert_eq!(receive("log"), None);
    assert_eq!(
        harness.logs.try_recv().unwrap(),
        "/Scripts/Trip.cs 4 hello Last_Stop True 1.5 Town 42 Enter"
    );
    assert_eq!(receive("completed"), Some(Outcome::Completed));
    assert_eq!(
        receive("failed"),
        Some(Outcome::Failed {
            message: "the subscription is closed".into(),
            stack: Some("at Trip.ScriptMain()".into()),
        })
    );
    for (id, reply, name) in [
        (1, Ok(Json::Null), "subscribed"),
        (1, Err(OperationError::Closed), "error"),
        (2, Ok(v1["notifications"]["ok"].clone()), "notifications"),
        (5, Ok(v1["lagged"]["ok"].clone()), "lagged"),
        (3, Ok(json!(r#""Enter""#)), "reply"),
    ] {
        harness.session.reply(CallId(id), reply);
        assert_eq!(next(&mut runner), v1[name]);
    }
}
