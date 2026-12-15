// Shareable links: the playground's inputs live in the URL fragment, so a
// link reproduces a merge without any server.
//
//   #z1.<base64url(deflate-raw(json))>   (browsers with CompressionStream)
//   #j1.<base64url(json)>                (fallback)
//
// json = {"p": path, "s": style, "b": base, "o": ours, "t": theirs}

function toBase64Url(bytes) {
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(text) {
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/");
  const bin = atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

async function pipe(bytes, stream) {
  const out = new Blob([bytes]).stream().pipeThrough(stream);
  return new Uint8Array(await new Response(out).arrayBuffer());
}

/** The fragment (without `#`) for these inputs. */
export async function encodeState(state) {
  const json = JSON.stringify({
    p: state.path, s: state.style, b: state.base, o: state.ours, t: state.theirs,
  });
  const bytes = new TextEncoder().encode(json);
  if (typeof CompressionStream === "function") {
    return "z1." + toBase64Url(await pipe(bytes, new CompressionStream("deflate-raw")));
  }
  return "j1." + toBase64Url(bytes);
}

/** The inputs in a fragment (with or without `#`), or null if it holds none. */
export async function decodeState(fragment) {
  const text = (fragment || "").replace(/^#/, "");
  try {
    let bytes;
    if (text.startsWith("z1.")) {
      bytes = await pipe(fromBase64Url(text.slice(3)), new DecompressionStream("deflate-raw"));
    } else if (text.startsWith("j1.")) {
      bytes = fromBase64Url(text.slice(3));
    } else {
      return null;
    }
    const v = JSON.parse(new TextDecoder().decode(bytes));
    const str = (x) => (typeof x === "string" ? x : "");
    return { path: str(v.p) || "a.txt", style: str(v.s) || "merge", base: str(v.b), ours: str(v.o), theirs: str(v.t) };
  } catch {
    return null;
  }
}
