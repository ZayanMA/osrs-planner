// `--smoke-ui`: run in the main window once the planner's page has loaded. Checks the page
// rendered, what WebGL the webview offers, and — when there's a local wiki copy — opens the wiki
// map's quest tree in 3D and checks three.js draws into a WebGL canvas. Leaves its findings in
// window.__smoke (done: true when finished), which the app polls.
(() => {
  if (window.__smokeStarted) return;
  window.__smokeStarted = true;
  const out = { done: false, url: location.href, errors: [] };
  window.__smoke = out;
  addEventListener("error", (e) => out.errors.push(String(e.message || e)));
  addEventListener("unhandledrejection", (e) => out.errors.push(String(e.reason)));
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const waitFor = async (fn, ms) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      const v = fn();
      if (v) return v;
      await sleep(250);
    }
    return null;
  };

  out.userAgent = navigator.userAgent;
  const probe = document.createElement("canvas");
  const gl2 = probe.getContext("webgl2");
  const gl = gl2 || document.createElement("canvas").getContext("webgl");
  out.webgl2 = !!gl2;
  out.webgl = !!gl;
  if (gl) {
    const info = gl.getExtension("WEBGL_debug_renderer_info");
    out.renderer = info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER);
    out.glVersion = gl.getParameter(gl.VERSION);
  }

  (async () => {
    try {
      out.rendered = !!(await waitFor(() => document.querySelector("#root")?.children.length > 0, 20000));
      out.background = getComputedStyle(document.body).backgroundColor;
      const wiki = await fetch("/api/wiki").then((r) => r.json()).catch(() => null);
      out.wikiAvailable = !!(wiki && wiki.available && !wiki.needsDatabase);
      if (!out.wikiAvailable) return;

      location.hash = "#/map/quests?focus=" + encodeURIComponent("Cook's Assistant");
      const box = await waitFor(
        () => [...document.querySelectorAll("label")].find((l) => /3D view/.test(l.textContent))?.querySelector("input[type=checkbox]"),
        30000,
      );
      out.toggleFound = !!box;
      if (!box) return;
      box.click();

      // three.js's canvas is the one with a WebGL context (the 2D graph's has a 2d one).
      const found = await waitFor(() => {
        for (const c of document.querySelectorAll("canvas")) {
          const ctx = c.getContext("webgl2") || c.getContext("webgl");
          if (ctx) return { c, ctx };
        }
        return null;
      }, 30000);
      out.canvas3d = !!found;
      if (!found) return;
      const { c, ctx } = found;
      out.canvasSize = [c.width, c.height];
      out.contextLost = ctx.isContextLost();

      // Count draw calls for a few seconds, and grab one frame right after it's drawn (before
      // the browser presents and clears it) to see it isn't blank.
      let draws = 0;
      let grab = false;
      for (const name of ["drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced"]) {
        const fn = ctx[name];
        if (typeof fn !== "function") continue;
        ctx[name] = function (...args) {
          draws++;
          if (grab) {
            grab = false;
            queueMicrotask(() => (out.frame = c.toDataURL("image/png")));
          }
          return fn.apply(this, args);
        };
      }
      await sleep(3000);
      grab = true;
      await sleep(2000);
      out.draws = draws;
      out.glError = ctx.getError();
      if (out.frame) {
        const img = new Image();
        await new Promise((r) => ((img.onload = r), (img.onerror = r), (img.src = out.frame)));
        const s = document.createElement("canvas");
        s.width = img.width;
        s.height = img.height;
        const g = s.getContext("2d");
        g.drawImage(img, 0, 0);
        const px = g.getImageData(0, 0, s.width, s.height).data;
        const first = [px[0], px[1], px[2]];
        let differ = 0;
        for (let i = 0; i < px.length; i += 4) {
          if (Math.abs(px[i] - first[0]) + Math.abs(px[i + 1] - first[1]) + Math.abs(px[i + 2] - first[2]) > 30) differ++;
        }
        out.framePixelsDrawn = differ;
      }
    } catch (e) {
      out.errors.push(String(e && e.stack ? e.stack : e));
    } finally {
      out.done = true;
    }
  })();
})();
