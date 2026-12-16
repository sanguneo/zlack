const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");
const vm = require("node:vm");

const navigation = require("../src-tauri/slack-navigation.cjs");

const BASE = "https://app.slack.com/client/T1/C1";
const classify = (href) => navigation.classify(href, BASE);
const preload = readFileSync(require.resolve("../src-tauri/preload.js"), "utf8");
const navigationScript = preload.slice(
  preload.indexOf("const ZLACK_SLACK_HOST_RE"),
  preload.indexOf("// 5. Slack attachment downloads"),
);

// A made-up token in the shape Slack uses; never a real one.
const WORKSPACE_LOGIN = "https://app.slack.com/t/acme-team/login/z-app-1111111111-2222222222-faketoken0123";

function createWindow(nativeWindow = null) {
  const navigations = [];
  const externalUrls = [];
  const clickListeners = [];
  const window = {
    location: {
      get href() { return navigations.at(-1) || BASE; },
      set href(value) { navigations.push(value); },
    },
    open() { return nativeWindow; },
  };
  vm.runInNewContext(navigationScript, {
    URL,
    window,
    zlackIsSlackFileDownload: () => false,
    document: {
      addEventListener(type, listener) {
        if (type === "click") clickListeners.push(listener);
      },
      body: { appendChild() {} },
      createElement() {
        return {
          style: {},
          setAttribute() {},
          dispatchEvent() { return true; },
          remove() {},
        };
      },
    },
    MouseEvent: class {
      constructor() { this.defaultPrevented = false; }
    },
    ZlackSlackNavigation: navigation,
    tauriInvoke(command, { url }) {
      assert.equal(command, "open_external_url");
      externalUrls.push(url);
      return Promise.resolve();
    },
  });
  const click = (href, target) => {
    const anchor = { href, target, closest: () => anchor };
    const event = {
      target: anchor,
      defaultPrevented: false,
      preventDefault() { this.defaultPrevented = true; },
      stopImmediatePropagation() {},
    };
    clickListeners.forEach((listener) => listener(event));
    return event;
  };
  return { window, navigations, externalUrls, click };
}

test("Add a workspace flows load in the WebView", () => {
  for (const href of [
    "https://slack.com/signin",
    "https://slack.com/signin?redir=%2Fgantry%2Fauth",
    "https://slack.com/signin/find",
    "https://slack.com/workspace-signin",
    "https://slack.com/get-started#/createnew",
    "https://slack.com/get-started#/find",
    "https://slack.com/create",
    "https://app.slack.com/ssb/signin",
    "https://acme.slack.com/",
    "https://acme.slack.com",
    "https://acme.slack.com/sso/saml/start",
    "https://acme.enterprise.slack.com/",
    "https://join.slack.com/t/acme/shared_invite/zt-abc",
    "https://slack.com/checkcookie?redir=x",
    "/signin",
  ]) {
    assert.equal(classify(href), "signin", href);
  }
});

test("Open on the signed-in workspace list signs that workspace in here", () => {
  for (const href of [
    WORKSPACE_LOGIN,
    `${WORKSPACE_LOGIN}/`,
    `${WORKSPACE_LOGIN}?entry_point=your_workspaces`,
    "https://app.slack.com/t/acme/login/z-app-1-2-x_y-z",
    "/t/acme/login/z-app-1111111111-2222222222-faketoken0123",
  ]) {
    assert.equal(classify(href), "signin", href);
  }
});

test("only the exact workspace login shape on app.slack.com is a sign-in", () => {
  for (const href of [
    "https://app.slack.com/t/acme",
    "https://app.slack.com/t/acme/admin",
    "https://app.slack.com/t/acme/login",
    "https://app.slack.com/t/acme/login/",
    "https://app.slack.com/t/acme/login/faketoken0123",
    "https://app.slack.com/t/acme/login/z-app-abc-2222222222-faketoken0123",
    `${WORKSPACE_LOGIN}/extra`,
    "https://app.slack.com/t/acme/other/z-app-1111111111-2222222222-faketoken0123",
    "https://app.slack.com/t/-acme/login/z-app-1111111111-2222222222-faketoken0123",
    "https://app.slack.com/t/ac.me/login/z-app-1111111111-2222222222-faketoken0123",
    "https://app.slack.com/x/t/acme/login/z-app-1111111111-2222222222-faketoken0123",
  ]) {
    assert.equal(classify(href), null, href);
  }
  // Not app.slack.com: the usual rules apply.
  assert.equal(
    classify("https://acme.slack.com/t/acme/login/z-app-1111111111-2222222222-faketoken0123"),
    "external",
  );
  assert.equal(
    classify("https://app.slack.com.evil.example/t/acme/login/z-app-1111111111-2222222222-faketoken0123"),
    "external",
  );
  assert.equal(classify(WORKSPACE_LOGIN.replace("https:", "http:")), "external");
});

test("clicking Open (target=_blank) loads the workspace login in this window", () => {
  const { navigations, externalUrls, click } = createWindow();
  const event = click(WORKSPACE_LOGIN, "_blank");
  assert.equal(event.defaultPrevented, true);
  assert.deepEqual(navigations, [WORKSPACE_LOGIN]);
  assert.deepEqual(externalUrls, []);
});

test("client routes keep the existing in-app handling", () => {
  for (const href of [
    "https://app.slack.com/client",
    "https://app.slack.com/client/T123/C456",
    "https://acme.slack.com/client",
    "https://acme.slack.com/archives/C123/p1700000000000100",
  ]) {
    assert.equal(classify(href), "app", href);
  }
});

test("other Slack pages open in the OS browser", () => {
  for (const href of [
    "https://slack.com/help/articles/123",
    "https://slack.com/intl/en-gb/help",
    "https://slack.com/pricing",
    "https://slack.com/apps/A123",
    "https://acme.slack.com/admin",
    "https://slack.com/signinx",
    "https://example.com/signin",
  ]) {
    assert.equal(classify(href), "external", href);
  }
});

test("file/API hosts, app.slack.com pages and non-http URLs are left alone", () => {
  for (const href of [
    "https://files.slack.com/files-pri/T1-F1/download/a.pdf",
    "https://api.slack.com/apps",
    "https://app.slack.com/huddle/T1/C1",
    "https://user:pass@slack.com/signin",
    "slack://open?team=T1",
    "mailto:a@example.com",
    "javascript:alert(1)",
    "",
  ]) {
    assert.equal(classify(href), null, href);
  }
});

test("look-alike hosts are not treated as Slack", () => {
  assert.equal(classify("https://evilslack.com/signin"), "external");
  assert.equal(classify("https://slack.com.evil.example/signin"), "external");
  assert.equal(navigation.isWorkspaceHost("evilslack.com"), false);
  assert.equal(navigation.isWorkspaceHost("acme.slack.com"), true);
  assert.equal(navigation.isWorkspaceHost("app.slack.com"), false);
  assert.equal(navigation.isWorkspaceHost("files.slack.com"), false);
});

test("HTTP Slack routes are external, never in-WebView routes", () => {
  for (const href of [
    "http://slack.com/signin",
    "http://slack.com/get-started",
    "http://app.slack.com/client/T1/C1",
    "http://acme.slack.com/archives/C1",
    "http://acme.slack.com/",
    "http://join.slack.com/t/acme/shared_invite/abc",
  ]) {
    assert.equal(classify(href), "external", href);
  }
  assert.equal(navigation.classify("/signin", "http://slack.com/"), "external");
});

test("window.open sends HTTP Slack pages to the external handler", () => {
  for (const href of [
    "http://slack.com/signin",
    "http://app.slack.com/client/T1/C1",
    "http://acme.slack.com/archives/C1",
  ]) {
    const { window, navigations, externalUrls } = createWindow();
    window.open(href);
    assert.deepEqual(navigations, [], href);
    assert.deepEqual(externalUrls, [href], href);
  }
});

for (const args of [[], [""], ["about:blank"]]) {
  test(`blank window.open(${args.map(JSON.stringify).join()}) supports deferred sign-in`, () => {
    const { window, navigations, externalUrls } = createWindow();
    const popup = window.open(...args);
    assert.deepEqual(navigations, []);
    assert.ok(popup);

    popup.location.href = "https://slack.com/signin";

    assert.deepEqual(navigations, ["https://slack.com/signin"]);
    assert.deepEqual(externalUrls, []);
  });
}

test("deferred windows send HTTP Slack sign-in to the external handler", () => {
  const { window, navigations, externalUrls } = createWindow();
  const popup = window.open("about:blank");

  popup.location = "http://slack.com/signin";

  assert.deepEqual(navigations, []);
  assert.deepEqual(externalUrls, ["http://slack.com/signin"]);
});

test("blank window.open preserves a native window when one is created", () => {
  const nativeWindow = {};
  const { window, navigations } = createWindow(nativeWindow);

  assert.equal(window.open(), nativeWindow);
  assert.deepEqual(navigations, []);
});
