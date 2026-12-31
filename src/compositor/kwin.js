// Reports the virtual desktops and the windows to serpantinum-core on every change, as the lists
// Umbriel sends. KWin keeps one set of desktops, so every output gets all of them.

function listed(w) {
    return !w.skipTaskbar && (w.normalWindow || w.dialog);
}

function report() {
    const ids = workspace.desktops.map(d => d.id);
    const place = (output, desktop) => output.name + ":" + (ids.indexOf(desktop.id) + 1);
    const home = w => (w.onAllDesktops || !w.output || !w.desktops.length ? "" : place(w.output, w.desktops[0]));
    const windows = workspace.windowList().filter(listed);
    const occupied = {};
    for (const w of windows) {
        if (w.onAllDesktops || !w.output) continue;
        for (const d of w.desktops) occupied[place(w.output, d)] = true;
    }
    const workspaces = [];
    for (const output of workspace.screens) {
        const current = workspace.currentDesktopForScreen ? workspace.currentDesktopForScreen(output) : workspace.currentDesktop;
        for (const d of workspace.desktops) {
            const id = place(output, d);
            workspaces.push({
                id: id,
                index: ids.indexOf(d.id) + 1,
                output: output.name,
                active: d.id === current.id,
                focused: d.id === current.id && output.name === workspace.activeScreen.name,
                occupied: occupied[id] === true,
            });
        }
    }
    const active = workspace.activeWindow;
    callDBus("@BUS@", "/kwin", "org.serpantinum.Core.KWin", "Update", JSON.stringify({
        workspaces: workspaces,
        windows: windows.map(w => ({
            id: String(w.internalId),
            app_id: w.desktopFileName || w.resourceClass,
            title: w.caption,
            active: w === active,
            output: w.output ? w.output.name : "",
            workspace: home(w),
        })),
    }));
}

// Plasma's desktop shares the layer of the shell's wallpaper and covers it when raised above
function lift() {
    const order = workspace.stackingOrder;
    let desktop = -1;
    order.forEach((w, i) => {
        if (w.desktopWindow) desktop = i;
    });
    for (let i = 0; i < desktop; i++) {
        if (order[i].layer === order[desktop].layer && !order[i].desktopWindow) workspace.raiseWindow(order[i]);
    }
}

function watch(w) {
    w.captionChanged.connect(report);
    w.windowClassChanged.connect(report);
    w.desktopFileNameChanged.connect(report);
    w.desktopsChanged.connect(report);
    w.outputChanged.connect(report);
    w.skipTaskbarChanged.connect(report);
    if (w.desktopWindow) w.stackingOrderChanged.connect(lift);
}

workspace.windowList().forEach(watch);
workspace.windowAdded.connect(w => {
    watch(w);
    lift();
    report();
});
workspace.windowRemoved.connect(report);
workspace.windowActivated.connect(report);
workspace.currentDesktopChanged.connect(report);
workspace.desktopsChanged.connect(report);
workspace.screensChanged.connect(report);
lift();
report();
