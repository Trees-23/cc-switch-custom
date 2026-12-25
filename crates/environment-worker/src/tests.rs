use super::*;
use std::sync::Arc;

fn setup() -> (tempfile::TempDir, Manifest) {
    let base = tempfile::Builder::new().prefix("brimdeck-lab-").tempdir().unwrap();
    let state_root=base.path().join("state"); fs::create_dir(&state_root).unwrap();
    let mut targets=Vec::new();
    for env in ["windows","wsl:Ubuntu:kdm"] {
        for tool in ["claude","codex"] {
            let root=base.path().join(format!("{}-{tool}",if env=="windows"{"win"}else{"wsl"}));
            fs::create_dir(&root).unwrap();
            let content=if tool=="claude" {"{\"hooks\":{\"keep\":true},\"env\":{\"CUSTOM_KEEP\":\"yes\"},\"model\":\"original\"}"}
                else {"# keep-comment\nmodel=\"original\"\n[mcp_servers.keep]\ncommand=\"unchanged\"\n"};
            fs::write(root.join(if tool=="claude"{"settings.json"}else{"config.toml"}),content).unwrap();
            targets.push(Target{environment:env.into(),tool:tool.into(),root});
        }
    }
    let profiles=["claude","codex"].into_iter().flat_map(|tool|["a","b"].into_iter().map(move|id|Profile{
        id:format!("{tool}-{id}"),tool:tool.into(),group:"Fixture station".into(),name:id.into(),model:format!("model-{id}"),
        endpoint:"https://fixture.invalid/v1".into(),key:format!("fixture-key-{id}"),
    })).collect();
    (base,Manifest{version:1,mode:"sandbox-v1".into(),state_root,targets,profiles})
}
fn request(operation:&str,env:&str,tool:&str,profile:Option<&str>,rev:Option<&str>)->Request{
    Request{version:1,request_id:"test-1".into(),operation:operation.into(),environment:Some(env.into()),tool:Some(tool.into()),
        profile_id:profile.map(str::to_string),expected_revision:rev.map(str::to_string)}
}
fn state(w:&Worker,env:&str,tool:&str)->Value{w.dispatch(&request("state",env,tool,None,None)).unwrap()}

#[test]
fn four_bindings_switch_independently_and_restore_exact_bytes(){
    let (_base,m)=setup(); let w=Worker::new(m.clone()).unwrap();
    let originals:Vec<_>=m.targets.iter().map(|t|fs::read(w.paths(t).0).unwrap()).collect();
    for (i,t) in m.targets.iter().enumerate(){
        let before:Vec<_>=m.targets.iter().map(|t|fs::read(w.paths(t).0).unwrap()).collect();
        let rev=state(&w,&t.environment,&t.tool)["revision"].as_str().unwrap().to_string();
        w.dispatch(&request("switch",&t.environment,&t.tool,Some(&format!("{}-a",t.tool)),Some(&rev))).unwrap();
        for (j,other) in m.targets.iter().enumerate(){
            let content=fs::read(w.paths(other).0).unwrap();
            if i==j {assert_ne!(content,before[j]);}else{assert_eq!(content,before[j]);}
        }
        let content=fs::read_to_string(w.paths(t).0).unwrap();
        if t.tool=="claude" {let v:Value=serde_json::from_str(&content).unwrap(); assert_eq!(v["hooks"]["keep"],true);assert_eq!(v["env"]["CUSTOM_KEEP"],"yes");}
        else {assert!(content.contains("# keep-comment"));assert!(content.contains("[mcp_servers.keep]"));assert!(content.contains("requires_openai_auth = false"));}
    }
    for (i,t) in m.targets.iter().enumerate(){
        let s=state(&w,&t.environment,&t.tool);
        w.dispatch(&request("restore",&t.environment,&t.tool,None,s["revision"].as_str())).unwrap();
        assert_eq!(fs::read(w.paths(t).0).unwrap(),originals[i]);
    }
}
#[test]
fn compare_and_swap_rejects_stale_client_and_external_edits(){
    let (_base,m)=setup();let w=Worker::new(m.clone()).unwrap();let t=&m.targets[0];
    let rev=state(&w,&t.environment,&t.tool)["revision"].as_str().unwrap().to_string();
    let change=request("switch",&t.environment,&t.tool,Some("claude-a"),Some(&rev));
    w.dispatch(&change).unwrap();
    assert_eq!(w.dispatch(&change).unwrap_err(),BridgeError("revision_conflict"));
    let s=state(&w,&t.environment,&t.tool);assert_eq!(s["profileId"],"claude-a");
    fs::write(w.paths(t).0,"{\"model\":\"external\"}").unwrap();
    let s=state(&w,&t.environment,&t.tool);assert_eq!(s["externalChange"],true);assert!(s["profileId"].is_null());
}
#[test]
fn unknown_targets_profiles_and_versions_never_write(){
    let (_base,m)=setup();let w=Worker::new(m.clone()).unwrap();let t=&m.targets[0];let path=w.paths(t).0;
    let original=fs::read(&path).unwrap();
    assert_eq!(w.dispatch(&request("state","bad","claude",None,None)).unwrap_err(),BridgeError("unknown_target"));
    let s=state(&w,&t.environment,&t.tool);
    assert_eq!(w.dispatch(&request("switch",&t.environment,&t.tool,Some("codex-a"),s["revision"].as_str())).unwrap_err(),BridgeError("unknown_profile"));
    let mut bad=request("state",&t.environment,&t.tool,None,None);bad.version=99;
    assert_eq!(w.dispatch(&bad).unwrap_err(),BridgeError("unsupported_version"));assert_eq!(fs::read(&path).unwrap(),original);
}
#[test]
fn malformed_config_and_active_codex_profile_are_preserved(){
    let (_base,m)=setup();let w=Worker::new(m.clone()).unwrap();
    for (idx,body) in [(0,"{broken"),(1,"profile=\"work\"\n[profiles.work]\nmodel_provider=\"other\"\n")]{
        let t=&m.targets[idx];let path=w.paths(t).0;fs::write(&path,body).unwrap();let s=state(&w,&t.environment,&t.tool);
        assert!(w.dispatch(&request("switch",&t.environment,&t.tool,Some(&format!("{}-a",t.tool)),s["revision"].as_str())).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(),body);
    }
}
#[test]
fn pending_write_recovers_after_restart_but_never_overwrites_conflict(){
    let (_base,m)=setup();let w=Worker::new(m.clone()).unwrap();let t=&m.targets[0];let (file,dir)=w.paths(t);
    fs::create_dir_all(&dir).unwrap();let before=bytes(&file).unwrap();let after=Some(b"{\"model\":\"recovered\"}".to_vec());
    let journal=Journal{before,after:after.clone(),state:State{profile_id:Some("claude-a".into()),published_revision:Some(revision(after.as_deref()))}};
    json_write(&dir.join("pending.json"),&journal).unwrap();
    let fresh=Worker::new(m.clone()).unwrap();assert_eq!(state(&fresh,&t.environment,&t.tool)["profileId"],"claude-a");
    assert_eq!(bytes(&file).unwrap(),after);assert!(!dir.join("pending.json").exists());
    json_write(&dir.join("pending.json"),&journal).unwrap();fs::write(&file,b"external").unwrap();
    assert_eq!(fresh.dispatch(&request("state",&t.environment,&t.tool,None,None)).unwrap_err(),BridgeError("recovery_conflict"));
    assert_eq!(fs::read(&file).unwrap(),b"external");
}
#[test]
fn two_worker_process_equivalent_instances_serialize_same_target(){
    let (_base,m)=setup();let w=Arc::new(Worker::new(m).unwrap());let rev=state(&w,"windows","claude")["revision"].as_str().unwrap().to_string();
    let barrier=Arc::new(std::sync::Barrier::new(3));
    let handles:Vec<_>=["claude-a","claude-b"].into_iter().map(|id|{let w=w.clone();let b=barrier.clone();let rev=rev.clone();std::thread::spawn(move||{b.wait();w.dispatch(&request("switch","windows","claude",Some(id),Some(&rev)))})}).collect();
    barrier.wait();let results:Vec<_>=handles.into_iter().map(|h|h.join().unwrap()).collect();assert_eq!(results.iter().filter(|r|r.is_ok()).count(),1);
    assert_eq!(results.iter().filter(|r|**r==Err(BridgeError("revision_conflict"))).count(),1);
}
#[test]
fn catalog_and_state_never_disclose_keys_endpoints_or_config_paths(){
    let (_base,m)=setup();let w=Worker::new(m.clone()).unwrap();let cat=w.dispatch(&request("catalog","windows","claude",None,None)).unwrap().to_string();
    assert!(!cat.contains("fixture-key"));assert!(!cat.contains("fixture.invalid"));assert!(!cat.contains("stateRoot"));
}
#[test]
fn ordinary_production_roots_are_rejected(){
    let (_base,mut m)=setup();m.targets[0].root=std::env::temp_dir();assert!(matches!(Worker::new(m),Err(BridgeError("sandbox_only"))));
}
#[test]
fn nested_targets_are_rejected(){
    let (_base,mut m)=setup();let nested=m.targets[0].root.join("nested");fs::create_dir(&nested).unwrap();m.targets[1].root=nested;
    assert!(matches!(Worker::new(m),Err(BridgeError("overlapping_targets"))));
}
