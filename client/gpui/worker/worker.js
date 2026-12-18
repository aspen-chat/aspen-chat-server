// The worker the web build does its long work in (`client/gpui/worker`), asked by
// `aspen_client_io::worker`. Each question is `{ id, job, values }` and each answer `{ id, answer }`,
// its bytes handed over rather than copied. It says `{ started: true }` once it can answer.
//
// A panic leaves the module unfit to be asked again, so whatever it throws ends the worker, which
// the page hears of as `{ ended: true }`, or as an `error` where nothing was awaiting it.

import init, { decode_picture, solve_puzzle, unpack_font } from "./aspen_worker.js";

const JOBS = {
  puzzle: (challenge, bits, from, to) => solve_puzzle(challenge, bits, from, to),
  font: (woff2) => unpack_font(woff2),
  picture: async (file, want) => (await decode_picture(file, want))?.parts(),
};

/** The memory `answer` holds, to hand over. */
function handed_over(answer) {
  const parts = Array.isArray(answer) ? answer : [answer];
  return parts.filter((part) => part instanceof Uint8Array).map((part) => part.buffer);
}

function end(error) {
  console.error("the worker ended", error);
  postMessage({ ended: true });
  close();
}

const started = init();
started.then(() => postMessage({ started: true }), end);

// Set before anything is awaited, or what is asked meanwhile would be lost.
onmessage = async ({ data: { id, job, values } }) => {
  await started;
  try {
    const answer = await JOBS[job](...values);
    postMessage({ id, answer }, handed_over(answer));
  } catch (error) {
    end(error);
  }
};
