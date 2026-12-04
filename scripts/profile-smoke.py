#!/usr/bin/env python3
"""Two independent Chromium processes, a disposable Lune database and an encrypted round trip.

python scripts/profile-smoke.py target/debug/lune [--chromium /path/to/chrome]
"""

import base64
import secrets
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
from smoke import CONFIG, KEY, TITLE, arguments, setup

PROFILE = "/api/user/profile"
SETTINGS = "/play-stats?section=account"


def login(page, username, secret, english=True, *, rejected=False):
    page.get_by_label("Username" if english else "用户名", exact=True).fill(username)
    page.get_by_label("Password" if english else "密码", exact=True).fill(secret)
    page.get_by_role(
        "button", name="Sign in" if english else "登录", exact=True
    ).click()
    if rejected:
        expect(page.get_by_role("alert")).to_contain_text(
            "Invalid username or password" if english else "用户名或密码无效"
        )
    else:
        expect(page.locator("input[name=nickname]")).to_be_visible()


def password(page, old, new):
    page.get_by_role("tab", name="Password", exact=True).click()
    for field, val in [
        ("currentPassword", old),
        ("newPassword", new),
        ("confirmPassword", new),
    ]:
        page.locator(f"input[name={field}]").fill(val)
    page.get_by_role("button", name="Save password", exact=True).click()


def raw_profile(page):
    response = page.request.get(PROFILE)
    assert response.ok, response.status
    return response.json()


def run(app, browsers, upstream):
    app.login().close()
    app.client.json(CONFIG, method="PUT", data=upstream.config())
    name = "viewer_" + secrets.token_hex(4)
    old, new, owner_new, redeploy, phrase = [
        secrets.token_urlsafe(18) for _ in range(5)
    ]
    ordinary = browsers[0].new_context(base_url=app.client.origin, locale="en-US")
    mobile = browsers[1].new_context(
        base_url=app.client.origin,
        locale="en-US",
        viewport={"width": 360, "height": 780},
        is_mobile=True,
        has_touch=True,
    )
    mobile.add_init_script("localStorage.setItem('lune.language', 'zh')")
    owner = browsers[0].new_context(base_url=app.client.origin, locale="en-US")
    p, q, admin = [c.new_page() for c in (ordinary, mobile, owner)]
    errors = []
    for page in (p, q, admin):
        page.on("pageerror", lambda e: errors.append(str(e)))
    r = ordinary.request.post(
        "/api/register",
        data={"username": name, "password": old, "confirmPassword": old},
    )
    assert r.ok and ordinary.request.get("/api/session").json()["role"] == "user"
    value = {
        "title": TITLE,
        "cover": "",
        "source_name": "Observatory",
        "year": "2026",
        "total_episodes": 4,
    }
    for path, kind, fields in [
        ("/api/favorites", "favorite", {}),
        (
            "/api/playrecords",
            "record",
            {"play_time": 37, "total_time": 100, "index": 2},
        ),
    ]:
        assert ordinary.request.post(
            path, data={"key": KEY, kind: {**value, **fields}}
        ).ok
    before = {
        path: ordinary.request.get(path).json()[KEY]
        for path in ["/api/favorites", "/api/playrecords"]
    }
    p.goto(SETTINGS)
    q.goto(SETTINGS)
    login(q, name, old, False)
    assert raw_profile(q)["avatar"] is None
    p.get_by_role("tab", name="Password", exact=True).click()
    expect(p.get_by_label("Sign-in username")).to_have_value(name)
    expect(p.locator("input[name=nickname]")).not_to_be_visible()
    p.get_by_role("tab", name="Profile & avatar", exact=True).click()
    expect(p.get_by_label("Sign-in username")).not_to_be_visible()
    nick = "流星 Pilot"
    nickname = p.get_by_label("Nickname", exact=True)
    nickname.fill("X" * 41)
    nickname.press("Enter")
    expect(p.get_by_role("alert")).to_contain_text("up to 40 characters")
    nickname.fill(nick)
    nickname.press("Enter")
    expect(p.get_by_text("Nickname saved.", exact=True)).to_be_visible()
    button = p.get_by_role("button", name="Use Crescent avatar")
    button.focus()
    button.press("Enter")
    expect(p.get_by_text("Avatar saved.", exact=True)).to_be_visible()
    preset = raw_profile(p)["avatar"]
    assert preset
    menu = p.get_by_role("button", name="Account menu", exact=True)
    menu.press("Enter")
    expect(p.get_by_role("dialog").get_by_text(nick, exact=True)).to_be_visible()
    p.keyboard.press("Escape")
    q.reload()
    expect(q.get_by_label("上传头像")).to_have_css("opacity", "0")
    expect(q.locator("label.avatar-upload")).to_have_text("上传头像")
    expect(q.get_by_label("昵称", exact=True)).to_have_value(nick)
    assert raw_profile(q)["avatar"] == preset
    expect(q.locator(".profile-identity img")).to_have_attribute(
        "src", "data:image/png;base64," + preset
    )
    assert q.evaluate("document.documentElement.scrollWidth <= innerWidth"), (
        "mobile overflow"
    )
    q.get_by_role("button", name="移除头像").click()
    expect(q.get_by_text("已恢复默认头像。", exact=True)).to_be_visible()
    p.reload()
    expect(p.locator(".profile-identity img")).to_have_count(0)
    upload = p.get_by_label("Upload avatar")
    jpeg = p.evaluate("""() => {const c=document.createElement('canvas'); c.width=320;c.height=240;
        c.getContext('2d').fillRect(0,0,320,240);return c.toDataURL('image/jpeg').split(',')[1]}""")
    with p.expect_file_chooser() as chooser:
        p.get_by_role("button", name="Use Planet avatar").focus()
        p.keyboard.press("Tab")
        expect(upload).to_be_focused()
        p.keyboard.press("Enter")
    chooser.value.set_files(
        {
            "name": "photo.jpg",
            "mimeType": "image/jpeg",
            "buffer": base64.b64decode(jpeg),
        }
    )
    expect(p.get_by_text("Avatar saved.", exact=True)).to_be_visible()
    uploaded = raw_profile(p)["avatar"]
    assert uploaded != preset
    assert p.locator(".profile-identity img").evaluate("im=>im.naturalWidth") == 160
    for data in (b"<svg/>", b"\x89PNG\r\n\x1a\ntruncated"):
        with p.expect_response(
            lambda r: r.url.endswith(PROFILE + "/avatar") and r.request.method == "PUT"
        ) as result:
            upload.set_input_files(
                {"name": "bad.png", "mimeType": "image/png", "buffer": data}
            )
        assert result.value.status == 400
        expect(p.get_by_role("alert")).to_contain_text("Choose a valid PNG or JPEG")
        assert raw_profile(q)["avatar"] == uploaded
    response = ordinary.request.put(PROFILE + "/avatar", data=bytes(1024 * 1024 + 1))
    assert response.status == 413 and response.json()["error"]
    # A retry with a valid file after a rejected one must replace the persisted avatar.
    p.get_by_role("button", name="Use Planet avatar").click()
    expect(p.get_by_text("Avatar saved.", exact=True)).to_be_visible()
    chosen = raw_profile(p)["avatar"]
    assert chosen not in (uploaded, preset)
    q.reload()
    expect(q.locator(".profile-identity img")).to_have_attribute(
        "src", "data:image/png;base64," + chosen
    )
    print(
        "PASS ordinary account, keyboard, mobile, second browser, select/upload/replace/remove, invalid input",
        flush=True,
    )

    password(p, "incorrect fixture", new)
    expect(p.get_by_role("alert")).to_contain_text("Current password is incorrect")
    password(p, old, new)
    expect(p.get_by_label("Username", exact=True)).to_be_visible()
    assert (
        q.request.get("/api/session").status == 401
        and p.request.get(PROFILE).status == 401
    )
    q.get_by_role("link", name="观看记录", exact=True).click()
    expect(q.get_by_label("用户名", exact=True)).to_be_visible()
    q.goto(SETTINGS)
    login(q, name, old, False, rejected=True)
    login(q, name, new, False)
    assert raw_profile(q)["username"] == name
    for path, record in before.items():
        assert q.request.get(path).json()[KEY] == record
    q.goto("/play-stats")
    expect(q.get_by_role("heading", name=TITLE)).to_be_visible()
    expect(q.locator("progress").first).to_have_attribute("value", "37")
    q.goto("/favorites")
    expect(q.get_by_text(TITLE, exact=True).first).to_be_visible()
    print(
        "PASS all prior sessions revoked, old login refused, new login, favorites and resume position",
        flush=True,
    )

    admin.goto(SETTINGS)
    login(admin, app.owner, app.secret)
    assert raw_profile(admin)["avatar"] is None
    export = owner.request.post(
        "/api/admin/data_migration/export", data={"password": phrase}
    )
    assert export.ok
    password(admin, app.secret, owner_new)
    login(admin, app.owner, owner_new)
    q.goto(SETTINGS)
    q.get_by_role("button", name="移除头像").click()
    expect(q.get_by_text("已恢复默认头像。")).to_be_visible()
    restored = owner.request.post(
        "/api/admin/data_migration/import",
        multipart={
            "file": {
                "name": "fixture.dat",
                "mimeType": "application/octet-stream",
                "buffer": export.body(),
            },
            "password": phrase,
        },
    )
    assert restored.ok, restored.status
    assert (
        q.request.get(PROFILE).status == 401
        and owner.request.get(PROFILE).status == 401
    )
    app.stop()
    app.start()
    q.goto(SETTINGS)
    login(q, name, new, False)
    assert raw_profile(q)["avatar"] == chosen and raw_profile(q)["nickname"] == nick
    for path, record in before.items():
        assert q.request.get(path).json()[KEY] == record
    admin.goto(SETTINGS)
    login(admin, app.owner, app.secret, rejected=True)
    login(admin, app.owner, owner_new)
    app.stop()
    app.env["PASSWORD"] = redeploy
    app.start()
    assert owner.request.get("/api/session").json()["role"] == "owner"
    assert mobile.request.get("/api/session").ok
    app.stop()
    app.env["LUNE_RESET_PASSWORD"] = "true"
    app.start()
    assert (
        owner.request.get("/api/session").status == 401
        and mobile.request.get("/api/session").ok
    )
    admin.goto(SETTINGS)
    login(admin, app.owner, owner_new, rejected=True)
    login(admin, app.owner, redeploy)
    assert not errors, errors
    print(
        "PASS encrypted restore, preserved owner across restart, and explicit recovery revokes only the owner session",
        flush=True,
    )


if __name__ == "__main__":
    args = arguments(__doc__, browser=True)
    with setup(args.binary) as (app, upstream), sync_playwright() as pw:
        options = {"executable_path": str(args.chromium)} if args.chromium else {}
        with (
            pw.chromium.launch(**options) as desktop,
            pw.chromium.launch(**options) as phone,
        ):
            run(app, [desktop, phone], upstream)
