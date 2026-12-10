import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { EventEmitter, once } from "node:events";
import { parsePlaylist } from "./playlist.ts";
import { Zip } from "./zip.ts";
import { transfer } from "./transfer.ts";
import { lanes } from "./overlay.ts";
import {
  autoSkip,
  makeSegments,
  normalizePreset,
  windowFor,
} from "./skipping.ts";
import { adjacentEpisode, jump, seekStep } from "./playback.ts";
import { bufferWindow } from "./streamPolicy.ts";
import {
  audioChoices,
  bindHlsChoices,
  selectAudio,
  watchMediaChoices,
} from "./mediaChoices.ts";

test("restored presets distinguish missing, malformed and explicitly empty segments", () => {
  for (const value of [null, "old", {}, { segments: {} }, { segments: [null] }])
    assert.equal(normalizePreset(value), null);
  assert.deepEqual(normalizePreset({ segments: [] }), {
    title: "",
    segments: [],
  });
  const ending = makeSegments(0, 20, 180)[0];
  const preset = normalizePreset({
    title: "Series",
    segments: [
      null,
      { ...ending, end: "180" },
      { ...ending, remainingTime: null },
      ending,
    ],
  });
  assert.deepEqual(preset, { title: "Series", segments: [ending] });
  assert.deepEqual(windowFor(preset.segments[0], 240), [220, 240]);
});

test("keyboard episode changes drop every legacy index and seek value in either direction", () => {
  const params = new URLSearchParams(
    "source=test&id=2&index=1&t=19&t=33&time=42&tag=a&tag=b",
  );
  for (const delta of [-1, 1]) {
    const updated = adjacentEpisode(params, 2, delta, 3);
    assert.equal(
      updated.toString(),
      `source=test&id=2&tag=a&tag=b&episode=${2 + delta}`,
    );
  }
  assert.equal(params.get("time"), "42");
  assert.equal(adjacentEpisode(params, 1, -1, 3), null);
  assert.equal(adjacentEpisode(params, 3, 1, 3), null);
});

test("adjustable seeks respect bounds and skip gaps in the direction of travel", () => {
  for (const raw of [null, "", "0", "2", "3.5", "61", "invalid"])
    assert.equal(seekStep(raw), 5);
  for (const seconds of [3, 12, 60])
    assert.equal(seekStep(String(seconds)), seconds);
  const video = {
    currentTime: 20,
    seekable: { length: 2, start: (i) => [5, 40][i], end: (i) => [25, 90][i] },
  };
  jump(video, 10);
  assert.equal(video.currentTime, 40);
  jump(video, -10);
  assert.equal(video.currentTime, 25);
  jump(video, -60);
  assert.equal(video.currentTime, 5);
  video.currentTime = 80;
  jump(video, 60);
  assert.equal(video.currentTime, 90);
});

test("paused playback reads further ahead unless the data saver is active", () => {
  const playing = bufferWindow("auto", 1, false, true, "healthy", 2_000_000);
  const paused = bufferWindow("auto", 1, false, true, "healthy", 2_000_000, true);
  assert.equal(playing.maxBufferLength, 30);
  assert.ok(paused.maxBufferLength > 90, `paused window ${paused.maxBufferLength}`);
  assert.ok(paused.maxBufferLength <= 300);
  assert.equal(paused.maxBufferSize, playing.maxBufferSize * 2);
  // A 2 Mbps stream: 96 MB is about 384 seconds, so the 180 second target applies.
  assert.equal(paused.maxBufferLength, 180);
  const compact = bufferWindow("auto", 1, true, true, "unknown", 0, true);
  assert.equal(compact.maxBufferLength, 90);
  const saving = bufferWindow("saving", 1, false, true, "healthy", 2_000_000, true);
  assert.equal(saving.maxBufferLength, 12);
  assert.equal(saving.maxBufferSize, 12 * 1024 ** 2);
  const heavy = bufferWindow("auto", 1, false, true, "healthy", 20_000_000, true);
  // 20 Mbps: the doubled 96 MB budget is about 38 seconds of media.
  assert.ok(heavy.maxBufferLength >= 38 && heavy.maxBufferLength <= 40);
});

test("audio selections distinguish repeated names and enable a single track", () => {
  const video = {
    audioTracks: ["eng", "zho", "zho"].map((language, i) => ({
      label: "SoundHandler",
      language,
      enabled: i === 0,
    })),
  };
  assert.deepEqual(audioChoices(video), {
    labels: [
      "SoundHandler · eng",
      "SoundHandler · zho (2)",
      "SoundHandler · zho (3)",
    ],
    selected: 0,
  });
  selectAudio(video, 1);
  assert.deepEqual(
    video.audioTracks.map((track) => track.enabled),
    [false, true, false],
  );
  selectAudio(video, 3);
  assert.equal(audioChoices(video).selected, 1);
  assert.deepEqual(audioChoices({}), { labels: [], selected: -1 });
});

test("HLS track updates use the bound playback engine until it is destroyed", () => {
  class Engine extends EventEmitter {
    static Events = {
      AUDIO_TRACKS_UPDATED: "update",
      AUDIO_TRACK_SWITCHED: "switch",
      MANIFEST_PARSED: "manifest",
      LEVELS_UPDATED: "levels",
      LEVEL_SWITCHING: "level-change",
      SUBTITLE_TRACKS_UPDATED: "subtitles",
      SUBTITLE_TRACK_SWITCH: "subtitle-change",
      ERROR: "stream-error",
      DESTROYING: "destroy",
    };
    audioTracks = [];
    audioTrack = -1;
  }
  const video = new EventTarget();
  const engine = new Engine();
  let tracks;
  const unwatch = watchMediaChoices(video, () => {
    tracks = audioChoices(video);
  });
  bindHlsChoices(video, engine);
  engine.audioTracks = [
    { name: "Dub", lang: "eng" },
    { name: "Dub", lang: "zho" },
  ];
  engine.emit("update");
  assert.deepEqual(tracks.labels, ["Dub · eng", "Dub · zho"]);
  selectAudio(video, 1);
  engine.emit("switch");
  assert.equal(tracks.selected, 1);
  engine.emit("destroy");
  assert.deepEqual(tracks, { labels: [], selected: -1 });
  unwatch();
  assert.equal(engine.listenerCount("update"), 0);
});

const base = "https://media.test/m/vod.m3u8";
test("selects the lowest bandwidth self-contained variant", () => {
  const master =
    '#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="alt",URI="audio.m3u8"\n#EXT-X-STREAM-INF:BANDWIDTH=100,AUDIO="alt"\nmuted.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=500\nhigh.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=200\nlow.m3u8';
  assert.deepEqual(parsePlaylist(master, base), {
    variant: "https://media.test/m/low.m3u8",
  });
});
test("archives keys, maps and shared byte-range files once and preserves media order", () => {
  const playlist =
    '#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI="key?sig=a"\n#EXT-X-MAP:URI="../init.mp4"\n#EXTINF:1,\n#EXT-X-BYTERANGE:80@0\nv.m4s\n#EXTINF:1,\n#EXT-X-BYTERANGE:40\nv.m4s\n#EXT-X-ENDLIST';
  const p = parsePlaylist(playlist, base);
  assert.deepEqual(
    p.assets.map((a) => a.url),
    [
      "https://media.test/m/key?sig=a",
      "https://media.test/init.mp4",
      "https://media.test/m/v.m4s",
    ],
  );
  assert.equal(p.manifest.match(/media\/3.m4s/g).length, 2);
  assert.match(p.manifest, /URI="media\/1.key"/);
  assert.match(p.manifest, /URI="media\/2.mp4"/);
  assert.doesNotMatch(p.manifest, /sig=a|https:|\.\.\//);
});
test("rejects live, DRM, unsafe schemes and unresolved URI-bearing tags", () => {
  const vod = "#EXTM3U\n#EXTINF:4,\nseg.ts\n#EXT-X-ENDLIST";
  for (const [from, to, reason] of [
    ["#EXT-X-ENDLIST", "", "live"],
    ["seg.ts", "file:///tmp/file", "format"],
    ["#EXTINF", '#EXT-X-KEY:METHOD=SAMPLE-AES,URI="k"\n#EXTINF', "protected"],
    ["#EXTINF", '#EXT-X-UNKNOWN:URI="u"\n#EXTINF', "format"],
  ]) {
    assert.throws(() => parsePlaylist(vod.replace(from, to), base), {
      message: reason,
    });
  }
});
test("relative outros follow runtime duration and manually revisited intros can play", () => {
  const segments = makeSegments(12, 25, 120);
  assert.deepEqual(windowFor(segments[1], 180), [155, 180]);
  assert.equal(windowFor(segments[1], 20), null);
  assert.throws(() => makeSegments(80, 50, 120));
  const video = Object.assign(new EventTarget(), {
    currentTime: 0,
    duration: 180,
    paused: true,
    ended: false,
    seeking: false,
    seekable: { length: 1, start: () => 0, end: () => 0 },
  });
  const detach = autoSkip(video, segments);
  video.paused = false;
  video.dispatchEvent(new Event("playing"));
  assert.equal(video.currentTime, 0);
  video.seekable.end = () => 180;
  video.dispatchEvent(new Event("timeupdate"));
  assert.equal(video.currentTime, 12);
  video.currentTime = 1;
  video.dispatchEvent(new Event("timeupdate"));
  assert.equal(video.currentTime, 1);
  video.currentTime = 156;
  video.dispatchEvent(new Event("timeupdate"));
  assert.equal(video.currentTime, 180);
  detach();
});
test("danmu rendering has bounded simultaneous lanes and retains later comments", () => {
  const comments = [0, 0, 0, 5].map((time, i) => ({
    time,
    mode: i === 0 ? 2 : 0,
    text: String(i),
    color: "#fff",
  }));
  const rows = lanes(comments, 2);
  assert.deepEqual(
    rows.map((r) => r.map((c) => c.text)),
    [["1", "3"], ["0"]],
  );
});
function memoryDisk() {
  let data = Buffer.alloc(0),
    position = 0;
  return {
    write: async (b) => {
      data = Buffer.concat([
        data.subarray(0, position),
        b,
        data.subarray(position + b.length),
      ]);
      position += b.length;
    },
    seek: async (p) => {
      position = p;
    },
    truncate: async (n) => {
      data = data.subarray(0, n);
    },
    data: () => data,
  };
}
test("ZIP entry retry rolls back data and CRC; central directory addresses actual file bytes", async () => {
  const disk = memoryDisk(),
    zip = new Zip(disk),
    entry = await zip.entry("media/1.ts");
  await entry.write(Buffer.from("discard"));
  await entry.reset();
  await entry.write(Buffer.from("123456789"));
  await entry.finish();
  await zip.finish();
  const data = disk.data(),
    end = data.length - 22,
    dir = data.readUInt32LE(end + 16);
  assert.equal(data.readUInt32LE(end), 0x06054b50);
  assert.equal(data.readUInt32LE(dir), 0x02014b50);
  assert.equal(data.readUInt32LE(dir + 16), 0xcbf43926);
  assert.equal(data.readUInt32LE(dir + 24), 9);
  assert.equal(data.readUInt32LE(dir + 42), 0);
  assert.equal(data.subarray(40, 49).toString(), "123456789");
});
for (const behavior of ["resume", "restart", "mismatch", "verified"])
  test(`interrupted native download handles ${behavior}`, async (t) => {
    const calls = [];
    let saveData = false;
    const server = createServer((req, res) => {
      calls.push([req.headers.range, req.headers["if-range"], req.headers["save-data"]]);
      if (calls.length === 1) {
        res.writeHead(200, { "content-length": 6, etag: '"first"' });
        res.write("abc");
        setTimeout(() => res.destroy(), 50);
      } else if (behavior === "restart" || behavior === "verified") {
        res.writeHead(200, { "content-length": 6, etag: '"new"' });
        res.end("ABCDEF");
      } else {
        res.writeHead(206, {
          "content-range":
            behavior === "resume" ? "bytes 3-5/6" : "bytes 0-2/6",
          "content-length": 3,
          etag: '"first"',
        });
        res.end("def");
      }
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
      server.closeAllConnections();
      server.close();
    });
    const disk = memoryDisk();
    const job = transfer(
      `http://127.0.0.1:${server.address().port}/file`,
      new AbortController().signal,
      {
        write: disk.write,
        reset: async () => {
          await disk.truncate(0);
          await disk.seek(0);
        },
      },
      undefined,
      () => { saveData = true; },
      behavior === "verified" ? { saveData: () => saveData } : undefined,
    );
    if (behavior === "mismatch")
      await assert.rejects(job, { message: "range" });
    else {
      await job;
      assert.equal(
        disk.data().toString(),
        behavior === "resume" ? "abcdef" : "ABCDEF",
      );
    }
    assert.deepEqual(calls, [
      [undefined, undefined, undefined],
      behavior === "verified" ? [undefined, undefined, "on"] : ["bytes=3-", '"first"', undefined],
    ]);
  });
test("cancels during retry backoff without fetching again", async (t) => {
  let calls = 0;
  const server = createServer((_req, res) => {
    calls++;
    res.writeHead(503);
    res.end();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const action = new AbortController();
  await assert.rejects(
    transfer(
      `http://127.0.0.1:${server.address().port}`,
      action.signal,
      { write: async () => {}, reset: async () => {} },
      undefined,
      () => action.abort(),
    ),
    { name: "AbortError" },
  );
  assert.equal(calls, 1);
});

test("cancelling a stalled body closes its connection before the next chunk", async (t) => {
  let disconnected;
  const closed = new Promise((resolve) => {
    disconnected = resolve;
  });
  const server = createServer((_req, res) => {
    res.on("close", disconnected);
    res.writeHead(200, { "content-length": 200 });
    res.write("first chunk");
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const controller = new AbortController();
  let writes = 0;
  const job = transfer(
    `http://127.0.0.1:${server.address().port}`,
    controller.signal,
    {
      write: async () => {
        writes++;
        setTimeout(() => controller.abort(), 10);
      },
      reset: async () => assert.fail("cancelled transfer restarted"),
    },
  );
  await assert.rejects(job, { name: "AbortError" });
  await closed;
  assert.equal(writes, 1);
});

test("a shorter special remains playable when inherited intro and outro overlap completely", () => {
  const video = Object.assign(new EventTarget(), {
    duration: 80,
    currentTime: 0,
    paused: false,
    ended: false,
    seeking: false,
    seekable: { length: 1, start: () => 0, end: () => 80 },
  });
  const detach = autoSkip(video, makeSegments(50, 50, 300));
  assert.equal(video.currentTime, 0);
  video.currentTime = 50;
  video.dispatchEvent(new Event("timeupdate"));
  assert.equal(video.currentTime, 50);
  detach();
});
