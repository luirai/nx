use crate::account_switch::{SwitchFailure, SwitchStage};
use nx_continuation::{machine::State, store::ContinuationStore};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchNotice {
    Switching,
    Relaying,
    Stage(SwitchStage),
    Switched,
    NoResume(&'static str),
    AlreadyCurrent,
    Failed(&'static str),
    Resuming,
    DesktopAccepted(usize),
    DesktopReview(usize),
    Resumed,
    ResumeNeedsReview,
    ResumeSuperseded,
    ResumeSkipped,
    ResumeSkippedFor(&'static str, Option<u32>),
    ResumeMixed {
        done: usize,
        review: usize,
        replaced: usize,
        skipped: usize,
    },
}

pub type SwitchNoticeSink = Arc<dyn Fn(Option<&str>, SwitchNotice) + Send + Sync>;

impl SwitchNotice {
    pub(crate) fn is_result(self) -> bool {
        matches!(
            self,
            Self::Switched | Self::NoResume(_) | Self::AlreadyCurrent | Self::Failed(_)
        )
    }
    pub(crate) fn begins(self) -> bool {
        matches!(self, Self::Switching | Self::Relaying)
    }

    pub(crate) fn in_progress(self) -> bool {
        self.begins() || matches!(self, Self::Stage(_))
    }

    pub(crate) fn needs_attention(self) -> bool {
        match self {
            Self::Failed(_) | Self::ResumeNeedsReview | Self::DesktopReview(_) => true,
            Self::ResumeMixed { review, .. } => review > 0,
            _ => false,
        }
    }

    pub(crate) fn resume_outcome(self) -> bool {
        matches!(
            self,
            Self::Resumed
                | Self::ResumeSuperseded
                | Self::ResumeSkipped
                | Self::ResumeMixed { .. }
                | Self::ResumeNeedsReview
                | Self::DesktopReview(_)
        )
    }

    pub(crate) fn tone(self) -> &'static str {
        match self {
            Self::Switched
            | Self::Resumed
            | Self::AlreadyCurrent
            | Self::ResumeMixed {
                review: 0,
                replaced: 0,
                skipped: 0,
                ..
            } => "success",
            Self::Failed(_)
            | Self::NoResume(_)
            | Self::ResumeNeedsReview
            | Self::DesktopReview(_)
            | Self::ResumeSuperseded
            | Self::ResumeSkipped
            | Self::ResumeSkippedFor(..)
            | Self::ResumeMixed { .. } => "warning",
            _ => "progress",
        }
    }

    pub(crate) fn display_text(self) -> String {
        match self {
            Self::DesktopAccepted(n) => {
                return format!("桌面端已受理 {n} 项任务，正在核实启动情况")
            }
            Self::DesktopReview(n) => return format!("桌面端已受理 {n} 项任务，启动情况待核实"),
            _ => {}
        }
        if let Self::ResumeSkippedFor(message, Some(thread)) = self {
            return format!("{message} · {thread:08x}");
        }
        if let Self::ResumeMixed {
            done,
            review,
            replaced,
            skipped,
        } = self
        {
            return [
                ("已接续", done),
                ("待核实", review),
                ("已被新输入取代", replaced),
                ("已跳过", skipped),
            ]
            .into_iter()
            .filter(|(_, n)| *n > 0)
            .map(|(label, n)| format!("{label} {n}"))
            .collect::<Vec<_>>()
            .join(" · ");
        }
        self.text().to_owned()
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Switching => "正在准备切换账号…",
            Self::Relaying => "正在准备自动接力…",
            Self::Stage(stage) => match stage {
                SwitchStage::CheckingTarget => "正在核验目标账号凭据…",
                SwitchStage::StoppingDesktop => "正在停止客户端…",
                SwitchStage::SavingCredential => "正在保存当前账号凭据…",
                SwitchStage::ReplacingCredential => "正在更换账号凭据…",
                SwitchStage::VerifyingCredential => "正在核验新账号凭据…",
                SwitchStage::RestoringProjects => "正在恢复本地项目…",
                SwitchStage::RestartingDesktop => "正在重启客户端…",
                SwitchStage::RollingBack => "正在恢复切换前的账号…",
            },
            Self::Switched => "账号已切换",
            Self::NoResume(message) => message,
            Self::AlreadyCurrent => "已是当前账号",
            Self::Failed(message) => message,
            Self::Resuming => "账号已切换，正在接续任务…",
            Self::DesktopAccepted(_) => "桌面端已受理，正在核实启动情况",
            Self::DesktopReview(_) => "桌面端已受理，启动情况待核实",
            Self::Resumed => "任务已接续",
            Self::ResumeNeedsReview => "任务接续待核实",
            Self::ResumeSuperseded => "任务已被新输入取代",
            Self::ResumeSkipped => "任务已跳过",
            Self::ResumeSkippedFor(message, _) => message,
            Self::ResumeMixed {
                review: 0,
                replaced: 0,
                skipped: 0,
                ..
            } => "任务已接续",
            Self::ResumeMixed { .. } => "部分任务需要查看",
        }
    }
}

pub(super) fn failure_message(failure: &SwitchFailure) -> &'static str {
    if failure.recovery_needed {
        return "切换未完成，请先恢复账号";
    }
    match failure.code {
        "invalid_target" | "target_missing" | "target_unreadable" | "expected_target_mismatch" => {
            "目标账号凭据不可用，请重新登录"
        }
        "identity_mismatch" => "目标账号工作区不一致",
        "process_unavailable" => "无法确认桌面端运行状态",
        "reparse_point" => "账号文件路径异常，请检查",
        "lock_busy" => "账号正在使用，请稍后重试",
        "desktop_busy" => "桌面端仍有任务，稍后切换",
        "trigger_changed" | "quota_expired" => "额度状态已变化，已取消切换",
        "expected_auth_mismatch" | "source_mismatch" | "concurrent_mutation" => {
            "当前账号已变化，请重试"
        }
        "live_missing" => "当前账号凭据缺失，请重新登录",
        "live_unreadable" => "无法读取当前账号凭据",
        "commit_failed" => "未能确认切换后的账号",
        "publish_failed" => "无法写入目标账号凭据",
        "backup_failed" => "无法备份当前账号凭据",
        "snapshot_failed" => "无法保存账号快照",
        "readback_failed" => "写入后未能核实账号凭据",
        "continuation_store_failed" => "无法保存接续任务",
        "journal_failed" => "无法保存切换记录",
        "desktop_restore_pending" => "原账号已恢复，请手动打开桌面端",
        "workspace_not_migratable" => "当前项目无法迁移",
        "workspace_replace_failed" => "无法写入项目状态",
        code if code.starts_with("workspace_") => "无法恢复本地项目",
        "desktop_restart_failed" => "桌面端未能重启，切换未完成",
        "stop_failed" => "桌面端未能退出，切换未完成",
        _ => "账号切换未完成",
    }
}

pub(super) fn continuation_notice(
    ledger: &ContinuationStore,
    operation: &str,
) -> Option<SwitchNotice> {
    let mut waiting = false;
    let mut timed_out = false;
    let (mut accepted, mut admitted_review, mut desktops) = (0, 0, 0);
    let (mut review, mut started, mut replaced, mut skipped) = (0, 0, 0, 0);
    let mut tracked = HashSet::new();
    for attempt in ledger
        .attempts()
        .filter(|a| a.action().expected.switch_operation.as_deref() == Some(operation))
    {
        let cut = &attempt.action().cut;
        tracked.insert((cut.target.provider_thread.as_str(), cut.old_turn.as_str()));
        if cut.target.host == nx_continuation::machine::Host::ChatGptDesktop {
            desktops += 1;
            if matches!(
                attempt.admission(),
                Some(nx_continuation::machine::Admission::Accepted { .. })
            ) {
                match attempt.state() {
                    State::AwaitingStart => accepted += 1,
                    State::Reconciling => admitted_review += 1,
                    _ => {}
                }
            }
        }
        match attempt.presentation_state() {
            State::Started | State::SameTurnResumed | State::Finished => started += 1,
            State::Reconciling | State::Blocked | State::TurnFailed => review += 1,
            State::Superseded if attempt.desktop_later() => {}
            State::Superseded => replaced += 1,
            State::Cancelled => {
                skipped += 1;
                timed_out |= attempt.desktop_timeout_exhausted();
            }
            _ => waiting = true,
        }
    }
    let mixed_attempts = review > 0 && started > 0;
    let work = ledger.work_rows();
    for row in work.iter().filter(|r| {
        r.str_at("operation_id") == Some(operation)
            || r.str_at("review_operation") == Some(operation)
    }) {
        let cut = row.str_at("thread_id").zip(row.str_at("turn_id"));
        // The attempt is authoritative for this exact turn. Other work for
        // the same switch still participates before it has an attempt.
        if cut.is_some_and(|key| tracked.contains(&key)) {
            continue;
        }
        if let Some(key) = cut {
            tracked.insert(key);
        }
        if row.str_at("route") == Some("desktop") {
            desktops += 1;
        }
        match row.str_at("state") {
            Some("queued" | "sending" | "sent" | "awaiting_start" | "resuming") => waiting = true,
            Some("blocked" | "failed" | "uncertain") => review += 1,
            Some("done") if row.str_at("linked").is_some() => started += 1,
            Some("superseded") => replaced += 1,
            Some("skipped" | "retired") => skipped += 1,
            Some("unresolved") => review += 1,
            _ => {}
        }
    }
    if let Some((reason, thread, count)) =
        crate::desktop_resume::decision::skipped_reason(&ledger.data, operation, &tracked)
            .filter(|(reason, _, _)| *reason != "origin_changed")
    {
        desktops += count;
        skipped += count;
        if !waiting && started + review + replaced == 0 && skipped == 1 {
            return Some(SwitchNotice::ResumeSkippedFor(
                match reason {
                    "expired" => "账号已切换，原任务接续已超时",
                    "turn_changed"
                    | "changed_before_stop"
                    | "bridge_turn_changed"
                    | "successor_conflict" => "账号已切换，原轮次已结束或有新输入，未接续",
                    "writer_conflict" | "writer_changed" => "账号已切换，写入进程冲突，未接续",
                    "writer_missing" | "writer_unavailable" | "owner_unverified" => {
                        "账号已切换，任务归属未确认，未接续"
                    }
                    "work_conflict" | "turn_claimed" | "restricted" => {
                        "账号已切换，任务已受保护，未重复接续"
                    }
                    "desktop_not_restarted" => "账号已切换，桌面端未重启，未接续",
                    _ => "账号已切换，原任务未通过接续检查",
                },
                thread,
            ));
        }
    }
    if waiting && accepted > 0 {
        Some(SwitchNotice::DesktopAccepted(accepted))
    } else if waiting {
        Some(SwitchNotice::Resuming)
    } else if admitted_review > 0 && admitted_review == review && started + skipped + replaced == 0
    {
        Some(SwitchNotice::DesktopReview(admitted_review))
    } else if desktops > 1 && started + review + replaced + skipped > 1
        || (mixed_attempts || replaced + skipped > 0)
            && [started, review, replaced, skipped]
                .into_iter()
                .filter(|n| *n > 0)
                .count()
                > 1
    {
        Some(SwitchNotice::ResumeMixed {
            done: started,
            review,
            replaced,
            skipped,
        })
    } else if replaced > 0 {
        Some(SwitchNotice::ResumeSuperseded)
    } else if timed_out {
        Some(SwitchNotice::ResumeSkippedFor(
            "桌面校验超时，尚未发送",
            None,
        ))
    } else if skipped > 0 {
        Some(SwitchNotice::ResumeSkipped)
    } else if review > 0 {
        Some(SwitchNotice::ResumeNeedsReview)
    } else if started > 0 {
        Some(SwitchNotice::Resumed)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::continuation_exec::{self as exec, tests::Fixture};
    use nx_continuation::machine::{Attempt, Host};
    use nx_vault::json::Json;

    #[test]
    fn attention_is_independent_of_warning_color() {
        for notice in [
            SwitchNotice::ResumeSuperseded,
            SwitchNotice::ResumeSkipped,
            SwitchNotice::ResumeMixed {
                done: 1,
                review: 0,
                replaced: 1,
                skipped: 0,
            },
        ] {
            assert!(notice.resume_outcome());
            assert_eq!(notice.tone(), "warning");
            assert!(!notice.needs_attention());
        }
        assert!(SwitchNotice::Failed("切换未完成").needs_attention());
        assert!(SwitchNotice::DesktopReview(1).needs_attention());
        assert!(SwitchNotice::ResumeNeedsReview.needs_attention());
        assert!(SwitchNotice::ResumeMixed {
            done: 1,
            review: 1,
            replaced: 0,
            skipped: 0
        }
        .needs_attention());
    }

    #[test]
    fn switch_notice_automatic_reports_credential_stages_and_restart_in_order() {
        use crate::{
            ports::{FakeClock, FakeProcess, Ports},
            service::{Service, Store},
        };
        let root =
            std::env::temp_dir().join(format!("nx-switch-stages-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let from = "from@example.invalid";
        let to = "to@example.invalid";
        nx_vault::accounts::write_accounts(store.order_path(), &[from.into(), to.into()]).unwrap();
        let auth = |email: &str, id: &str| {
            let claims = format!(r#"{{"sub":"{id}","email":"{email}"}}"#);
            let claims = nx_vault::base64::encode_url_nopad(claims.as_bytes());
            format!(
                r#"{{"tokens":{{"account_id":"{id}","access_token":"test","id_token":"e30.{claims}.fixture"}}}}"#
            )
        };
        store.write_live_raw(auth(from, "from").as_bytes()).unwrap();
        store.write_snapshot(to, auth(to, "to").as_bytes()).unwrap();
        let live_hash = store.raw_fingerprint(store.auth_path()).unwrap();
        let target_hash = store
            .raw_fingerprint(&store.snapshot_path(to).unwrap())
            .unwrap();
        let mut ports = Ports::headless();
        ports.clock = Box::new(FakeClock::new(1_736_000_000));
        ports.process = Box::new(FakeProcess::new(true));
        let mut service = Service::with_ports(ports).with_store(store);
        let (send, receive) = std::sync::mpsc::channel();
        service.set_switch_notice_sink(Some(Arc::new(move |id, notice| {
            send.send((id.map(str::to_owned), notice)).unwrap();
        })));
        let expired =
            service.switch_automatic(from, to, &live_hash, &target_hash, 1_736_000_014, false);
        assert_eq!(expired.str_at("code"), Some("quota_expired"));
        assert!(expired.str_at("error").is_none());
        assert!(receive.try_recv().is_err());
        let result =
            service.switch_automatic(from, to, &live_hash, &target_hash, 1_736_000_060, false);
        assert_eq!(result.bool_at("committed"), Some(true), "{result:?}");
        let notices = receive.try_iter().collect::<Vec<_>>();
        assert!(notices
            .iter()
            .all(|(id, _)| id.as_deref() == result.str_at("operation_id")));
        assert_eq!(
            notices
                .into_iter()
                .map(|(_, notice)| notice)
                .collect::<Vec<_>>(),
            [
                SwitchNotice::Relaying,
                SwitchNotice::Stage(SwitchStage::CheckingTarget),
                SwitchNotice::Stage(SwitchStage::StoppingDesktop),
                SwitchNotice::Stage(SwitchStage::SavingCredential),
                SwitchNotice::Stage(SwitchStage::ReplacingCredential),
                SwitchNotice::Stage(SwitchStage::VerifyingCredential),
                SwitchNotice::Stage(SwitchStage::RestartingDesktop),
                SwitchNotice::Switched,
            ]
        );
        drop(service);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn settled_notice_separates_verified_competition_from_cancelled_and_shared() {
        for status in [
            SwitchNotice::ResumeSuperseded,
            SwitchNotice::ResumeSkipped,
            SwitchNotice::ResumeNeedsReview,
        ] {
            let fixture = Fixture::new(Host::ChatGptDesktop);
            let mut l = fixture.open();
            let r = fixture.reserve(&mut l).unwrap();
            let p = exec::change(&mut l, &r, 12, Attempt::begin)
                .unwrap()
                .unwrap();
            let accepted = exec::admission(&mut l, &p, 12, Some("receipt"), None, false)
                .unwrap()
                .unwrap();
            exec::change(&mut l, &accepted, 13, |a| match status {
                SwitchNotice::ResumeSuperseded => a.close_admitted("receipt", State::Superseded),
                SwitchNotice::ResumeSkipped => a.close_admitted("receipt", State::Cancelled),
                _ => a.close_shared("receipt"),
            })
            .unwrap()
            .unwrap();
            assert_eq!(
                continuation_notice(&fixture.open(), "switch-1"),
                Some(status)
            );
        }
        assert_eq!(
            SwitchNotice::ResumeMixed {
                done: 1,
                review: 2,
                replaced: 1,
                skipped: 0
            }
            .display_text(),
            "已接续 1 · 待核实 2 · 已被新输入取代 1"
        );
    }

    #[test]
    fn skipped_desktop_turn_reports_only_this_switch_and_a_short_thread() {
        let fixture = Fixture::new(Host::ChatGptDesktop);
        let mut ledger = fixture.open();
        let row = Json::object([("thread_id", "abcd1234-1111-2222-3333-444444444444".into())]);
        crate::desktop_resume::decision::record(
            &mut ledger.data,
            &row,
            "blocked",
            42,
            "capture",
            "none",
            ("skipped", "writer_missing"),
        );
        let notice = continuation_notice(&ledger, "blocked").unwrap();
        assert!(!notice.is_result());
        assert!(notice.display_text().contains("归属未确认"));
        assert!(notice.display_text().ends_with("abcd1234"));
        assert_eq!(continuation_notice(&ledger, "other"), None);
    }

    #[test]
    fn native_history_orphan_skip_and_balance_rescan_are_not_new_failures() {
        use crate::desktop_resume::decision::{append_skipped_details, record};
        use nx_continuation::SwitchFact;
        let fixture = Fixture::new(Host::ChatGptDesktop);
        let mut ledger = fixture.open();
        let mut facts = SwitchFact::from_switches(&ledger.data);
        let mut balance = facts[0].clone();
        balance.operation_id = "balance".into();
        balance.balance = true;
        balance.source = "auto".into();
        facts.push(balance);
        ledger.data.set(
            "switches",
            Json::Array(facts.iter().map(SwitchFact::to_json).collect()),
        );
        let mut row = ledger.work_rows().remove(0);
        record(
            &mut ledger.data,
            &row,
            "switch-1",
            11,
            "capture",
            "none",
            ("skipped", "owner_unverified"),
        );
        row.set("turn_id", "ffff0000-1111-2222-3333-444444444444".into());
        for (phase, reason) in [("capture", "owner_unverified"), ("bind", "work_conflict")] {
            record(
                &mut ledger.data,
                &row,
                "switch-1",
                12,
                phase,
                "Finished",
                ("skipped", reason),
            );
        }
        record(
            &mut ledger.data,
            &row,
            "balance",
            170,
            "capture",
            "none",
            ("skipped", "origin_changed"),
        );
        row.set("thread_id", "ffff2222-1111-2222-3333-444444444444".into());
        record(
            &mut ledger.data,
            &row,
            "balance",
            170,
            "capture",
            "none",
            ("skipped", "latest_unavailable"),
        );
        assert_eq!(continuation_notice(&ledger, "balance"), None);
        let mut details = ledger.work_rows();
        append_skipped_details(&ledger, &facts, &mut details);
        assert_eq!(details.len(), 2);
        assert_eq!(details[1].str_at("operation_id"), Some("switch-1"));
        let item =
            nx_continuation::presenter::display_item(&details[1], &Json::Null, &|_| true, false);
        assert_eq!(item.str_at("note"), Some("同一线程已有接续记录，未发送"));
        assert!(item.str_at("open_target").is_none() && item.str_at("retry_action").is_none());
        assert_eq!(ledger.attempts().count(), 0);
        row.set("thread_id", "ffff3333-1111-2222-3333-444444444444".into());
        record(
            &mut ledger.data,
            &row,
            "balance",
            170,
            "bind",
            "none",
            ("skipped", "writer_conflict"),
        );
        assert_eq!(
            continuation_notice(&ledger, "balance"),
            Some(SwitchNotice::ResumeSkippedFor(
                "账号已切换，写入进程冲突，未接续",
                Some(0xffff3333)
            ))
        );
    }

    #[test]
    fn desktop_notice_ignores_other_hosts_and_counts_distinct_targets() {
        let fixture = Fixture::new(Host::ChatGptDesktop);
        let mut ledger = fixture.open();
        for (thread, route, reason) in [
            ("abcd1234", "desktop", "turn_inactive"),
            ("00000001", "orca", "writer_missing"),
            ("00000002", "cli", "owner_unverified"),
            ("abcd1234", "desktop", "turn_inactive"),
            ("abcd5678", "desktop", "writer_missing"),
        ] {
            let row = Json::object([
                (
                    "thread_id",
                    format!("{thread}-1111-2222-3333-444444444444").into(),
                ),
                ("route", Json::from(route)),
            ]);
            crate::desktop_resume::decision::record(
                &mut ledger.data,
                &row,
                "notice",
                42,
                "capture",
                "none",
                ("skipped", reason),
            );
            let message = continuation_notice(&ledger, "notice")
                .unwrap()
                .display_text();
            if thread == "abcd5678" {
                assert_eq!(message, "已跳过 2");
            } else {
                assert!(message.ends_with("abcd1234"));
            }
        }
    }

    #[test]
    fn an_unverified_operation_is_not_an_active_send() {
        let fixture = Fixture::new(Host::ChatGptDesktop);
        let mut ledger = fixture.open();
        let reserved = fixture.reserve(&mut ledger).unwrap();
        let pending = exec::change(&mut ledger, &reserved, 12, Attempt::begin)
            .unwrap()
            .unwrap();
        exec::admission(&mut ledger, &pending, 12, None, None, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            continuation_notice(&ledger, "switch-1"),
            Some(SwitchNotice::ResumeNeedsReview)
        );
    }
    #[test]
    fn switch_notice_accounts_for_all_work_before_reporting_completion() {
        let fixture = Fixture::new(Host::CodexCli);
        let mut ledger = fixture.open();
        let reserved = fixture.reserve(&mut ledger).unwrap();
        let dispatching = exec::change(&mut ledger, &reserved, 12, Attempt::begin)
            .unwrap()
            .unwrap();
        let accepted = exec::admission(
            &mut ledger,
            &dispatching,
            12,
            Some("isolated-child"),
            None,
            false,
        )
        .unwrap()
        .unwrap();
        let started = exec::confirm(
            &mut ledger,
            &accepted,
            26,
            "cccccccc-1111-2222-3333-444444444444",
            &exec::StartedTurn {
                started_at: 25,
                ordinal: 2,
                finished: None,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(started.state(), State::Started);
        assert_eq!(
            continuation_notice(&ledger, "switch-1"),
            Some(SwitchNotice::Resumed)
        );

        let other_thread = "eeeeeeee-1111-2222-3333-444444444444";
        let mut row = ledger.work_rows().into_iter().next().unwrap();
        row.set("thread_id", Json::from(other_thread));
        row.set(
            "turn_id",
            Json::from("ffffffff-1111-2222-3333-444444444444"),
        );
        for (state, notice) in [
            ("queued", SwitchNotice::Resuming),
            ("sending", SwitchNotice::Resuming),
            ("sent", SwitchNotice::Resuming),
            ("resuming", SwitchNotice::Resuming),
            ("awaiting_start", SwitchNotice::Resuming),
            ("blocked", SwitchNotice::ResumeNeedsReview),
            ("failed", SwitchNotice::ResumeNeedsReview),
            ("uncertain", SwitchNotice::ResumeNeedsReview),
            ("done", SwitchNotice::Resumed),
        ] {
            row.set("state", state.into());
            ledger
                .data
                .get_mut("work")
                .unwrap()
                .set(other_thread, row.clone());
            assert_eq!(continuation_notice(&ledger, "switch-1"), Some(notice));
        }
        // A review row linked to this switch still participates when another
        // task already has an established attempt.
        row.set("state", "blocked".into());
        row.set("operation_id", Json::from("switch-2"));
        row.set("review_operation", Json::from("switch-1"));
        ledger
            .data
            .get_mut("work")
            .unwrap()
            .set(other_thread, row.clone());
        assert_eq!(
            continuation_notice(&ledger, "switch-1"),
            Some(SwitchNotice::ResumeNeedsReview)
        );
        row.set("state", "queued".into());
        row.set("operation_id", "switch-2".into());
        row.set("review_operation", Json::Null);
        ledger.data.get_mut("work").unwrap().set(other_thread, row);
        assert_eq!(
            continuation_notice(&ledger, "switch-1"),
            Some(SwitchNotice::Resumed)
        );
    }
}

#[test]
fn reliability_failure_messages() {
    for code in [
        "expected_auth_mismatch",
        "live_missing",
        "commit_failed",
        "publish_failed",
        "backup_failed",
        "readback_failed",
        "workspace_not_migratable",
    ] {
        let e = SwitchFailure {
            code,
            message: String::new(),
            recovery_needed: false,
            rollback_complete: true,
            rollback_order: vec![],
            recovery_file: None,
            workspace_recovery_file: None,
            journal_path: None,
        };
        assert_ne!(failure_message(&e), "账号切换未完成");
    }
}
