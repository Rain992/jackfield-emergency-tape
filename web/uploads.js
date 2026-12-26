"use strict";

// Uploads, by the open "tus" standard (tus.io): a file goes in pieces, one file after another, and carries on
// from where it stopped if the network breaks, the player restarts or the same file is chosen again.

// 8 MB at a time, so a break in the network costs little
const PIECE = 8 * 1024 * 1024;

// Files waiting or going, first one first. `n` is only for finding its row on the page, `id` is the player's name for
// the upload, `sent` is how much has arrived, `rate` is bytes a second and `note` is shown instead of the progress.
let uploadJobs = [],
  uploading = false,
  lastJob = 0;

// One request of the tus standard. The Error it throws has `again` set when it is worth trying again.
async function tusRequest(path, method, headers = {}, body) {
  let r;
  try {
    r = await fetch(path.startsWith("/") ? path : "/api/v1/" + path, {
      method,
      body,
      headers: { "tus-resumable": "1.0.0", ...headers },
    });
  } catch {
    const e = new Error("No contact");
    e.again = true;
    throw e;
  }
  if (r.ok) return r;
  let t = "";
  try {
    t = (await r.json()).error;
  } catch {}
  const e = new Error(t || "That did not work (" + r.status + ")");
  e.status = r.status;
  e.again = [408, 409, 423, 429, 500, 502, 503].includes(r.status);
  if (r.status === 401) askWhoWeAre();
  throw e;
}

// Files were dropped or chosen. One that matches an unfinished upload by name and size carries that one on.
function takeFiles(files) {
  for (const file of files) {
    if (!file.size) {
      toast(file.name + " is empty", true);
      continue;
    }
    const ext = file.name.split(".").pop().toLowerCase();
    if (!library.types.includes(ext)) {
      toast(file.name + " is not a type that can be used", true);
      continue;
    }
    const u = library.uploads.find(
      (u) =>
        u.length === file.size &&
        (u.name + "." + u.type).toLowerCase() === file.name.toLowerCase() &&
        !uploadJobs.some((j) => j.id === u.id),
    );
    uploadJobs.push({
      n: ++lastJob,
      station: stationId,
      file,
      sent: u ? u.offset : 0,
      id: u && u.id,
      note: "Waiting",
    });
  }
  drawTapes();
  runJobs();
}

// Stops an upload and deletes what has arrived. The player says 423 while the last piece is still being written, so
// it is asked again for up to ten seconds.
async function cancelJob(j) {
  j.stop = true;
  uploadJobs = uploadJobs.filter((x) => x !== j);
  drawTapes();
  if (j.id)
    for (let i = 0; i < 20; i++) {
      try {
        await tusRequest("stations/" + j.station + "/uploads/" + j.id, "DELETE");
        break;
      } catch (e) {
        if (e.status !== 423) break;
        await pause(500);
      }
    }
  loadTapes();
}

// Sends the waiting files one after another. Only one copy of this runs at a time.
async function runJobs() {
  if (uploading) return;
  uploading = true;
  while (uploadJobs.length) {
    const j = uploadJobs[0];
    try {
      await sendFile(j);
      if (!j.stop) toast("Uploaded. Checking it now");
    } catch (e) {
      if (!j.stop) toast(j.file.name + ": " + e.message, true);
    }
    uploadJobs = uploadJobs.filter((x) => x !== j);
    if (page === "tapes") await loadTapes();
  }
  uploading = false;
}

// Sends one file: make the upload, or ask how much of it is there, and then send pieces until it is done. After a
// break it waits a little longer each time, up to ten seconds, and starts again by asking.
async function sendFile(j) {
  const base = "stations/" + j.station + "/uploads";
  let wait = 1000,
    made = false;
  while (!j.stop) {
    try {
      if (!j.id) {
        const n = btoa(String.fromCharCode(...new TextEncoder().encode(j.file.name)));
        const r = await tusRequest(base, "POST", {
          "upload-length": String(j.file.size),
          "upload-metadata": "filename " + n,
        });
        j.id = r.headers.get("location").split("/").pop();
        j.sent = 0;
        made = true;
      } else if (!made) {
        j.sent = +(await tusRequest(base + "/" + j.id, "HEAD")).headers.get("upload-offset");
        made = true;
      }
      while (j.sent < j.file.size && !j.stop) {
        const t = performance.now(),
          b = j.file.slice(j.sent, j.sent + PIECE);
        const r = await tusRequest(
          base + "/" + j.id,
          "PATCH",
          { "upload-offset": String(j.sent), "content-type": "application/offset+octet-stream" },
          b,
        );
        j.sent = +r.headers.get("upload-offset");
        const v = b.size / ((performance.now() - t) / 1000);
        j.rate = j.rate ? j.rate * 0.8 + v * 0.2 : v;
        j.note = "";
        wait = 1000;
      }
      return;
    } catch (e) {
      if (j.stop) return;
      if (!e.again && e.status !== 401) throw e;
      j.note = e.message + ". Trying again";
      made = false;
      await pause(wait);
      wait = Math.min(wait * 2, 10000);
    }
  }
}
