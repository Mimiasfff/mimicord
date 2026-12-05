"use strict";

const peerCodes = (() => {
    const prefix = "MC1.";
    const maxBytes = 64_000;
    const encoder = new TextEncoder();

    function toBase64Url(bytes) {
        let binary = "";
        for (let offset = 0; offset < bytes.length; offset += 8192) {
            binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
        }
        return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    }

    async function encode(description) {
        const plain = JSON.stringify({ type: description.type, sdp: description.sdp });
        const bytes = encoder.encode(plain);
        if (bytes.length > maxBytes) throw Error("The generated call code is too long.");
        if (typeof CompressionStream !== "function") return plain;
        try {
            const stream = new Blob([bytes]).stream().pipeThrough(new CompressionStream("deflate"));
            const packed = prefix + toBase64Url(new Uint8Array(await new Response(stream).arrayBuffer()));
            return packed.length < plain.length ? packed : plain;
        } catch {
            return plain;
        }
    }

    async function unpack(payload) {
        if (!/^[A-Za-z0-9_-]+$/.test(payload) || payload.length % 4 === 1) {
            throw Error("Paste a complete invite or answer.");
        }
        if (typeof DecompressionStream !== "function") {
            throw Error("Update your WebView runtime to read the shorter call codes.");
        }

        let plain;
        try {
            const binary = atob(payload.replace(/-/g, "+").replace(/_/g, "/"));
            const bytes = Uint8Array.from(binary, char => char.charCodeAt(0));
            const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate"));
            const reader = stream.getReader();
            const decoder = new TextDecoder("utf-8", { fatal: true });
            let length = 0;
            plain = "";
            try {
                while (true) {
                    const { value, done } = await reader.read();
                    if (done) break;
                    length += value.length;
                    if (length > maxBytes) {
                        await reader.cancel();
                        throw Error("The decoded call code exceeds the size limit.");
                    }
                    plain += decoder.decode(value, { stream: true });
                }
                plain += decoder.decode();
            } finally {
                reader.releaseLock();
            }
        } catch {
            throw Error("That short call code is incomplete or invalid.");
        }
        return plain;
    }

    async function decode(input) {
        if (input.length > maxBytes) throw Error("This call code is too long.");
        const plain = input.startsWith(prefix)
            ? await unpack(input.slice(prefix.length).replace(/\s/g, "")) : input;
        let description;
        try { description = JSON.parse(plain); } catch { throw Error("Paste a complete invite or answer."); }
        if (!description || !["offer", "answer"].includes(description.type) || typeof description.sdp !== "string") {
            throw Error("That code is missing an invite or answer.");
        }
        return { type: description.type, sdp: description.sdp };
    }

    return { encode, decode };
})();
