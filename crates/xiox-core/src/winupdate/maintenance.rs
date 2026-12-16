//! Explicit Windows maintenance. Only a fixed operation from the displayed preview can run.
use super::{clean_handler, wait_child, win, CleanDeps, NativeCleaned, NativeCtx, NativeFound, NativeItem,
    UpdateVolumeCaches, WaitEnd, MAX_WAIT};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

const SETUP: &str = "Temporary Setup Files";
const DRIVERS: &str = "Device Driver Packages";
const DISM: &str = "dism_components";
const COMPACT: &str = "compact_os";

pub(crate) fn always_confirm(id: &str) -> bool {
    matches!(id, "windows_setup_files" | "windows_driver_packages" | DISM | COMPACT)
}

pub(super) fn items() -> [NativeItem; 4] {
    let setup = NativeItem {
        id: "windows_setup_files",
        group: crate::sysclean::GROUP,
        label: "Temporary Windows setup files",
        description: "Ask Windows Disk Cleanup to remove temporary installation files.",
        warning: Some("Finish installing or upgrading Windows first. Setup files may have to be downloaded again."),
        warning_extra: None,
        default_on: false,
        needs_admin: true,
        needs_preview: true,
        running: &["setuphost.exe", "cleanmgr.exe", "dism.exe", "tiworker.exe", "compact.exe"],
        analyze: |ctx| preview(ctx, SETUP, "cleanmgr.exe", Some(SETUP)),
        clean: |ctx, found| handler(ctx, found, SETUP),
    };
    [
        setup,
        NativeItem {
            id: "windows_driver_packages",
            label: "Previous device driver packages",
            description: "Ask Windows Disk Cleanup to remove old driver packages it considers redundant.",
            warning: Some("You may lose the option to roll back a device driver. Check that the current drivers work first."),
            analyze: |ctx| preview(ctx, DRIVERS, "cleanmgr.exe", Some(DRIVERS)),
            clean: |ctx, found| handler(ctx, found, DRIVERS),
            ..setup
        },
        NativeItem {
            id: DISM,
            label: "Windows component store (DISM)",
            description: "Remove superseded Windows components without resetting the update baseline.",
            warning: Some("Older components are removed immediately, without the usual waiting period. Windows may continue servicing after you cancel."),
            analyze: |ctx| preview(ctx, DISM, "dism.exe", None),
            clean: |ctx, found| tool(ctx, found, DISM, "dism.exe", &["/Online", "/Cleanup-Image", "/StartComponentCleanup", "/NoRestart"]),
            ..setup
        },
        NativeItem {
            id: COMPACT,
            label: "Compress Windows system files (CompactOS)",
            description: "Enable Windows system file compression. This changes a persistent Windows setting.",
            warning: Some("Compression can slow down this PC. To undo it, run compact.exe /CompactOS:never as administrator. Cancelling stops waiting only."),
            analyze: |ctx| preview(ctx, COMPACT, "compact.exe", None),
            clean: |ctx, found| tool(ctx, found, COMPACT, "compact.exe", &["/CompactOS:always"]),
            ..setup
        },
    ]
}

fn preview(ctx: &NativeCtx, key: &str, exe: &str, handler: Option<&'static str>) -> NativeFound {
    if ctx.cancel.load(Ordering::Relaxed) {
        return NativeFound::default();
    }
    if !win::system_dir().is_some_and(|dir| dir.join(exe).is_file())
        || handler.is_some_and(|h| !win::RealVolumeCaches(h).handler_exists())
    {
        return NativeFound { skipped: 1, detail: vec!["Windows does not offer this operation here.".into()], ..Default::default() };
    }
    NativeFound {
        items: vec![key.into()],
        count: 1,
        size_text: Some("Varies".into()),
        detail: vec![format!("Available via {exe}. Windows determines what is eligible when it runs.")],
        ..Default::default()
    }
}

fn ready(ctx: &NativeCtx, found: &NativeFound, key: &str) -> Result<(), NativeCleaned> {
    let reason = if ctx.cancel.load(Ordering::Relaxed) {
        "Cleanup interrupted"
    } else if found.items.as_slice() != [key] {
        crate::native::NO_PREVIEW
    } else if !crate::sys::is_admin() {
        "Skipped: administrator rights required"
    } else {
        return Ok(());
    };
    Err(NativeCleaned { notes: vec![reason.into()], ..Default::default() })
}

fn handler(ctx: &NativeCtx, found: &NativeFound, name: &'static str) -> NativeCleaned {
    if let Err(out) = ready(ctx, found, name) {
        return out;
    }
    let deps = CleanDeps {
        fs: &win::RealUpdateFiles,
        reg: &win::RealVolumeCaches(name),
        cleanmgr: &win::RealCleanmgr { system32: win::system_dir() },
        guard: ctx.guard,
        sleep: &std::thread::sleep,
    };
    clean_handler(&deps, name, ctx.cancel, NativeCleaned::default())
}

fn tool(ctx: &NativeCtx, found: &NativeFound, key: &str, exe: &str, args: &[&str]) -> NativeCleaned {
    if let Err(out) = ready(ctx, found, key) {
        return out;
    }
    let mut out = NativeCleaned::default();
    // Never terminate servicing mid-operation. The deadline bounds only our wait.
    let run = || {
        let dir = win::system_dir().ok_or("System32 not found")?;
        let child = Command::new(dir.join(exe)).args(args).current_dir(dir)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .creation_flags(0x0800_0000).spawn().map_err(|e| e.to_string())?;
        wait_child(&mut win::RealChild(child), ctx.cancel, MAX_WAIT, &std::thread::sleep)
    };
    match run() {
        Ok(WaitEnd::Exited(0)) => out.done.push(format!("{exe} finished. Space savings were not measured.")),
        Ok(WaitEnd::Exited(3010)) if key == DISM => out.done.push("Restart Windows to finish component cleanup.".into()),
        Ok(WaitEnd::Cancelled) => out.note(format!("Cancelled: stopped waiting for {exe}. Windows may continue.")),
        result => {
            out.failed = 1;
            out.note(match result {
                Ok(WaitEnd::TimedOut) => format!("{exe} is still running after one hour. Check Windows before retrying."),
                Ok(WaitEnd::Exited(code)) => format!("{exe} failed with code {code}."),
                Err(reason) => format!("{exe}: {reason}"),
                Ok(WaitEnd::Cancelled) => unreachable!(),
            });
        }
    }
    out
}
