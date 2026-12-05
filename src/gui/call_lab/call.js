"use strict";

const view = Object.fromEntries([
    "status", "microphone", "deafen", "screen", "transmit", "leave", "previews",
    "local-panel", "remote-panel", "preview", "remote-video", "remote-audio", "remote-share-audio", "include-share-audio",
    "incoming", "outgoing", "accept", "invite", "copy",
    "network-mode", "network-help", "relay-fields", "turn-url", "turn-user", "turn-secret",
    "setup", "audio-settings",
    "mic-level", "mic-state", "mic-input", "peer-level", "peer-state", "test-speakers", "play-audio",
].map(id => [id, document.getElementById(id)]));

const supported = window.isSecureContext && typeof RTCPeerConnection === "function";
const canCapture = typeof navigator.mediaDevices?.getDisplayMedia === "function";
const canUseMic = typeof navigator.mediaDevices?.getUserMedia === "function";
let peer = null;
let microphone = null;
let screen = null;
let screenAudio = null;
let sharing = false;
let deafened = false;
let negotiating = false;
let readingCode = false;
let dockVisible = true;
let changingMic = false;
let changingScreen = false;
let generation = 0;
let lastReportedState = "";
let micWanted = false;
let selectedInput = "";
const remoteAudio = [view["remote-audio"], view["remote-share-audio"]];
const playbackBlocked = new WeakSet();
const callTracks = [["audio", "audio"], ["video", "video"], ["screenAudio", "audio"]];
let audioContext = null;
let meterSource = null;
let analyser = null;
let samples = null;
let audioPoll = null;
let lastPackets = 0;
let lastEnergy = 0;
let lastDuration = 0;
let receivingAudio = false;
let lastSent = 0;
let sendingAudio = false;

function redrawAudio() {
    view["play-audio"].hidden = deafened || !remoteAudio.some(audio =>
        audio.srcObject && (audio.paused || playbackBlocked.has(audio)));
    view["test-speakers"].disabled = typeof AudioContext !== "function" || deafened;
    view["mic-state"].textContent = !microphone ? "Off"
        : !microphone.enabled ? "Muted"
        : !connected() ? "On · local input only"
        : sendingAudio ? "Sending audio" : "On · waiting for outgoing audio";
    view["peer-state"].textContent = deafened ? "Deafened"
        : !connected() ? "Connect to a peer"
        : remoteAudio.some(audio => playbackBlocked.has(audio)) ? "Playback blocked · select Play peer audio"
        : receivingAudio ? "Receiving audio" : "Waiting for peer audio";
    if (!microphone?.enabled) view["mic-level"].value = 0;
    if (!connected()) view["peer-level"].value = 0;
}

function activateAudioContext() {
    if (typeof AudioContext !== "function") return null;
    audioContext ??= new AudioContext();
    if (audioContext.state === "suspended") void audioContext.resume().catch(() => {});
    return audioContext;
}

function stopMicMeter() {
    meterSource?.disconnect();
    meterSource = analyser = samples = null;
}

function meterMicrophone(stream) {
    if (!audioContext) return;
    stopMicMeter();
    meterSource = audioContext.createMediaStreamSource(stream);
    analyser = audioContext.createAnalyser();
    analyser.fftSize = 1024;
    samples = new Float32Array(analyser.fftSize);
    meterSource.connect(analyser);
}

function level(value) {
    return Math.min(1, Math.max(0, value * 5));
}

function updateAudioPoll() {
    const enabled = dockVisible && !document.hidden && view["audio-settings"].open
        && (microphone?.enabled || connected());
    if (enabled && audioPoll === null) {
        audioPoll = setInterval(pollAudio, 250);
        pollAudio();
    } else if (!enabled && audioPoll !== null) {
        clearInterval(audioPoll);
        audioPoll = null;
    }
}

function pollAudio() {
    if (analyser && samples && microphone?.enabled) {
        analyser.getFloatTimeDomainData(samples);
        const energy = samples.reduce((sum, value) => sum + value * value, 0);
        view["mic-level"].value = level(Math.sqrt(energy / samples.length));
    }
    const connection = peer;
    const voice = connection?.voice;
    if (!connected() || !voice || connection.pollingAudio) return;
    connection.pollingAudio = true;
    void Promise.all([voice.receiver.getStats(), voice.sender.getStats()]).then(([received, sentReport]) => {
        if (peer !== connection || !connected()) return;
        const incoming = [...received.values()].find(stat => stat.type === "inbound-rtp" && stat.kind === "audio");
        const outgoing = [...sentReport.values()].find(stat => stat.type === "outbound-rtp" && stat.kind === "audio");
        const sent = outgoing?.packetsSent ?? 0;
        sendingAudio = sent > lastSent;
        lastSent = sent;
        const packets = incoming?.packetsReceived ?? 0;
        const energy = incoming?.totalAudioEnergy ?? 0;
        const duration = incoming?.totalSamplesDuration ?? 0;
        const sampleTime = duration - lastDuration;
        const volume = sampleTime > 0 ? Math.sqrt(Math.max(0, energy - lastEnergy) / sampleTime) : incoming?.audioLevel ?? 0;
        receivingAudio = packets > lastPackets;
        lastPackets = packets;
        lastEnergy = energy;
        lastDuration = duration;
        view["peer-level"].value = level(volume);
        redrawAudio();
    }).catch(() => {}).finally(() => { connection.pollingAudio = false; });
}

function playTrack(audio) {
    if (!audio.srcObject || deafened) return;
    const stream = audio.srcObject;
    void audio.play().then(() => {
        if (audio.srcObject !== stream) return;
        playbackBlocked.delete(audio);
        redrawAudio();
    }).catch(() => {
        if (audio.srcObject !== stream) return;
        playbackBlocked.add(audio);
        redrawAudio();
    });
}

function playPeerAudio() {
    remoteAudio.forEach(playTrack);
}

function connected() {
    return peer?.pc.connectionState === "connected";
}

function message(text) {
    view.status.textContent = text;
}

function networkSettings() {
    const mode = view["network-mode"].value;
    view["relay-fields"].hidden = mode !== "relay";
    for (const field of ["network-mode", "turn-url", "turn-user", "turn-secret"]) {
        view[field].disabled = !!peer || negotiating;
    }
    view["network-help"].textContent = mode === "relay"
        ? "Enter relay credentials from your provider. Both testers can configure their relay separately."
        : mode === "lan" ? "Connect without an internet discovery or relay server."
        : "Uses Google STUN to discover a direct connection. If it cannot connect, use a TURN relay.";
}

function redraw() {
    networkSettings();
    const isConnected = connected();
    view.invite.disabled = !supported || negotiating || readingCode || changingMic || !!peer;
    view.accept.disabled = !supported || negotiating || readingCode || changingMic || !view.incoming.value.trim()
        || (peer !== null && peer.pc.signalingState !== "have-local-offer");
    view.copy.disabled = !view.outgoing.value;
    view["setup"].hidden = isConnected;
    view.accept.textContent = readingCode ? "Reading code…" : "Connect";
    view.leave.disabled = !peer && !microphone && !screen && !changingMic && !changingScreen;
    view.microphone.disabled = !canUseMic || changingMic || negotiating;
    view["mic-input"].disabled = !canUseMic || changingMic || negotiating;
    view.microphone.textContent = !microphone ? "Enable microphone" : microphone.enabled ? "Mute microphone" : "Unmute microphone";
    view.microphone.setAttribute("aria-pressed", String(!!microphone?.enabled));
    view.deafen.textContent = deafened ? "Undeafen" : "Deafen";
    view.deafen.setAttribute("aria-pressed", String(deafened));
    view.screen.disabled = !canCapture || changingScreen;
    view["include-share-audio"].disabled = !canCapture || changingScreen || !!screen;
    view.screen.textContent = screen ? (sharing ? "Stop sharing" : "Stop preview") : (isConnected ? "Share screen" : "Preview screen");
    view.transmit.hidden = !screen || sharing || !isConnected;
    view.transmit.disabled = changingScreen;
    view["local-panel"].hidden = !screen;
    view.previews.hidden = view["local-panel"].hidden && view["remote-panel"].hidden;
    redrawAudio();
    updateAudioPoll();
    const state = peer ? "call-" + (isConnected ? "connected"
        : peer.pc.connectionState === "disconnected" ? "reconnecting" : "connecting") : "call-ready";
    if (state !== lastReportedState) {
        lastReportedState = state;
        window.ipc?.postMessage(state);
    }
}

function applyDeafen() {
    remoteAudio.forEach(audio => { audio.muted = deafened; });
    if (microphone) microphone.enabled = micWanted && !deafened;
    if (!deafened) playPeerAudio();
    redraw();
}

function closeCall(text = "Call ended.") {
    const closing = peer;
    peer = null;
    generation++;
    if (closing) clearTimeout(closing.connectTimer);
    closing?.pc.close();
    microphone?.stop();
    screen?.stop();
    screenAudio?.stop();
    microphone = screen = screenAudio = null;
    stopMicMeter();
    clearInterval(audioPoll);
    audioPoll = null;
    if (audioContext) void audioContext.close().catch(() => {});
    audioContext = null;
    micWanted = receivingAudio = sendingAudio = false;
    lastPackets = lastEnergy = lastDuration = lastSent = 0;
    sharing = negotiating = readingCode = changingMic = changingScreen = false;
    deafened = false;
    view.preview.srcObject = null;
    for (const audio of remoteAudio) {
        audio.srcObject = null;
        playbackBlocked.delete(audio);
    }
    view["remote-video"].srcObject = null;
    view["remote-panel"].hidden = true;
    view.incoming.value = view.outgoing.value = "";
    applyDeafen();
    message(text);
}

function newPeer() {
    const mode = view["network-mode"].value;
    const pc = new RTCPeerConnection(callNetwork.config(mode, {
        url: view["turn-url"].value,
        user: view["turn-user"].value,
        password: view["turn-secret"].value,
    }));
    const connection = { pc, mode, senders: {} };
    peer = connection;
    pc.addEventListener("track", ({ track, transceiver }) => {
        if (peer !== connection) return;
        const stream = new MediaStream([track]);
        if (track.kind === "audio") {
            const index = pc.getTransceivers().indexOf(transceiver);
            const audio = callTracks[index]?.[0] === "screenAudio" ? view["remote-share-audio"] : view["remote-audio"];
            audio.srcObject = stream;
            audio.muted = deafened;
            playTrack(audio);
            redrawAudio();
            return;
        }
        const video = view["remote-video"];
        video.srcObject = stream;
        const showVideo = () => {
            if (peer !== connection) return;
            view["remote-panel"].hidden = track.muted || track.readyState === "ended";
            redraw();
        };
        for (const event of ["mute", "unmute", "ended"]) track.addEventListener(event, showVideo);
        showVideo();
    });
    pc.addEventListener("connectionstatechange", () => {
        if (peer !== connection) return;
        switch (pc.connectionState) {
        case "connected":
            clearTimeout(connection.connectTimer);
            message("Peer connected.");
            void reportRoute(connection);
            break;
        case "disconnected": message("Connection interrupted. Waiting for your peer…"); break;
        case "failed":
        case "closed":
            closeCall(connection.mode === "relay"
                ? "Connection lost. Check that your TURN relay is reachable, then create a new invite."
                : "Could not connect directly. Set up a TURN relay and create a new invite.");
            return;
        }
        redraw();
    });
    return connection;
}

async function reportRoute(connection) {
    try {
        const route = await callNetwork.selectedRoute(connection.pc);
        if (route && peer === connection && connected() && view.status.textContent === "Peer connected.") {
            message(route === "relay" ? "Peer connected through a TURN relay." : "Peer connected directly.");
        }
    } catch {
        // A working call can continue when the route stats are unavailable.
    }
}

function watchConnection(connection, timeout) {
    if (peer !== connection || connected()) return;
    connection.connectTimer = setTimeout(() => {
        if (peer !== connection || connected()) return;
        closeCall(connection.mode === "relay"
            ? "The relay could not connect to your peer. Check the relay settings and try again."
            : "The networks could not connect directly. Configure a TURN relay and create a new invite.");
    }, timeout);
}

function bindTransceivers(connection) {
    connection.pc.getTransceivers().forEach((transceiver, index) => {
        const [name] = callTracks[index];
        transceiver.direction = "sendrecv";
        connection.senders[name] = transceiver.sender;
        if (name === "audio") connection.voice = transceiver;
    });
}

async function updateSenders(connection) {
    await connection.senders.audio.replaceTrack(microphone);
    await connection.senders.video.replaceTrack(sharing ? screen : null);
    await connection.senders.screenAudio.replaceTrack(sharing ? screenAudio : null);
}

async function parseCode(input) {
    const description = await peerCodes.decode(input);
    const types = [...description.sdp.matchAll(/^m=(\S+)/gm)].map(match => match[1]);
    if (types.length !== callTracks.length || types.some((kind, index) => kind !== callTracks[index][1])) {
        throw Error("That code is from an incompatible Call Lab build. Update both windows and create a fresh invite.");
    }
    return description;
}

function gatherIce(pc, timeout) {
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => finish(), timeout);
        function finish(error) {
            clearTimeout(timer);
            pc.removeEventListener("icegatheringstatechange", ready);
            pc.removeEventListener("signalingstatechange", ready);
            if (error) reject(error); else resolve();
        }
        function ready() {
            if (pc.iceGatheringState === "complete") finish();
            else if (pc.signalingState === "closed") finish(Error("The call was closed."));
        }
        pc.addEventListener("icegatheringstatechange", ready);
        pc.addEventListener("signalingstatechange", ready);
        ready();
    });
}

async function sendCode(connection, description) {
    await connection.pc.setLocalDescription(description);
    message(connection.mode === "relay" ? "Contacting the TURN relay…" : "Finding network routes…");
    await gatherIce(connection.pc, connection.mode === "relay" ? 15_000 : 8000);
    if (peer !== connection) return;
    const local = connection.pc.localDescription;
    const note = callNetwork.checkRoutes(connection.mode, local.sdp);
    const code = await peerCodes.encode(local);
    if (peer !== connection) return;
    view.outgoing.value = code;
    const ready = description.type === "offer"
        ? "Invite ready. Send the code to your peer." : "Answer ready. Send the code back to your peer.";
    message(ready + note);
}

async function negotiate(action) {
    const current = generation;
    negotiating = true;
    redraw();
    try {
        await action();
    } catch (error) {
        if (current === generation) closeCall(error.message || "The call could not be set up.");
    } finally {
        if (current === generation) {
            negotiating = false;
            redraw();
        }
    }
}

view.invite.onclick = () => negotiate(async () => {
    const connection = newPeer();
    for (const [, kind] of callTracks) {
        connection.pc.addTransceiver(kind, { direction: "sendrecv" });
    }
    bindTransceivers(connection);
    await updateSenders(connection);
    await sendCode(connection, await connection.pc.createOffer());
});

view.accept.onclick = async () => {
    const current = generation;
    if (readingCode || negotiating) return;
    readingCode = true;
    redraw();
    let code;
    try {
        code = await parseCode(view.incoming.value.trim());
    } catch (error) {
        if (generation === current) message(error.message);
        return;
    } finally {
        if (generation === current) {
            readingCode = false;
            redraw();
        }
    }
    if (generation !== current) return;
    if (code.type === "answer" && peer?.pc.signalingState !== "have-local-offer") {
        message("Create an invite before using an answer.");
        return;
    }
    if (code.type === "offer" && peer) {
        message("You already created an invite. End it before accepting a different invite.");
        return;
    }
    void negotiate(async () => {
        if (code.type === "answer") {
            const connection = peer;
            await connection.pc.setRemoteDescription(code);
            if (peer !== connection) return;
            if (!connected()) {
                message("Connecting to your peer…");
                watchConnection(connection, 35_000);
            }
        } else {
            const connection = newPeer();
            await connection.pc.setRemoteDescription(code);
            bindTransceivers(connection);
            await updateSenders(connection);
            await sendCode(connection, await connection.pc.createAnswer());
            watchConnection(connection, 90_000);
        }
        view.incoming.value = "";
    });
};

async function refreshInputs() {
    const current = generation;
    try {
        const devices = await navigator.mediaDevices.enumerateDevices();
        if (current !== generation) return;
        const select = view["mic-input"];
        const options = [new Option("System default", "")];
        for (const device of devices) {
            if (device.kind === "audioinput" && device.deviceId && device.deviceId !== "default") {
                options.push(new Option(device.label || ("Microphone " + options.length), device.deviceId));
            }
        }
        select.replaceChildren(...options);
        select.value = options.some(option => option.value === selectedInput) ? selectedInput : "";
    } catch {
        // The default device can still be used when enumeration is unavailable.
    }
}

async function selectMicrophone(deviceId) {
    const current = generation;
    const previous = microphone;
    let next = null;
    changingMic = true;
    activateAudioContext();
    redraw();
    try {
        const audio = {
            echoCancellation: true,
            noiseSuppression: true,
            autoGainControl: false,
            channelCount: { ideal: 1 },
        };
        if (deviceId) audio.deviceId = { exact: deviceId };
        const stream = await navigator.mediaDevices.getUserMedia({ audio, video: false });
        next = stream.getAudioTracks()[0];
        if (!next || current !== generation) {
            stream.getTracks().forEach(track => track.stop());
            if (!next && current === generation) throw Error("No audio input was returned.");
            return;
        }
        next.enabled = false;
        await peer?.senders.audio?.replaceTrack(next);
        if (current !== generation) {
            next.stop();
            return;
        }

        microphone = next;
        selectedInput = deviceId;
        if (!previous) micWanted = true;
        next.enabled = micWanted && !deafened;
        previous?.stop();
        try { meterMicrophone(stream); } catch { stopMicMeter(); }
        next.addEventListener("ended", () => {
            if (microphone === next) {
                microphone = null;
                stopMicMeter();
                message("Microphone disconnected. Select an input and enable it again.");
                redraw();
            }
        });
        void refreshInputs();
        message(previous ? "Microphone switched."
            : connected() ? "Microphone enabled." : "Microphone ready for the call.");
    } catch (error) {
        next?.stop();
        if (current === generation) {
            view["mic-input"].value = selectedInput;
            message(`Could not use that microphone. ${error.message}`);
        }
    } finally {
        if (current === generation) {
            changingMic = false;
            redraw();
        }
    }
}

view.microphone.onclick = () => {
    if (!microphone) return selectMicrophone(view["mic-input"].value);
    if (!microphone.enabled && deafened) {
        message("Undeafen before unmuting your microphone.");
    } else {
        micWanted = !micWanted;
        microphone.enabled = micWanted;
    }
    redraw();
};

view["mic-input"].onchange = () => {
    const deviceId = view["mic-input"].value;
    if (microphone) return selectMicrophone(deviceId);
    selectedInput = deviceId;
};

if (navigator.mediaDevices?.enumerateDevices) {
    navigator.mediaDevices.addEventListener("devicechange", refreshInputs);
    void refreshInputs();
}


async function stopScreen() {
    screen?.stop();
    screenAudio?.stop();
    screen = screenAudio = null;
    sharing = false;
    view.preview.srcObject = null;
    redraw();
    await Promise.all([peer?.senders.video?.replaceTrack(null), peer?.senders.screenAudio?.replaceTrack(null)]);
}

async function transmitScreen(track) {
    if (!connected() || track !== screen) return;
    const connection = peer;
    await connection.senders.video.replaceTrack(track);
    if (peer !== connection || track !== screen) return;
    sharing = true;
    if (screenAudio) {
        try {
            await connection.senders.screenAudio.replaceTrack(screenAudio);
        } catch {
            screenAudio?.stop();
            screenAudio = null;
        }
    }
    if (peer === connection && track === screen) {
        message(screenAudio ? "Sharing your screen and its audio."
            : view["include-share-audio"].checked
                ? "Sharing your screen without audio. Select a source that offers Share audio in the picker."
                : "Sharing your selected screen with your peer.");
    }
}

async function changeScreen(action) {
    const current = generation;
    changingScreen = true;
    redraw();
    try { await action(current); }
    catch (error) {
        if (current === generation) {
            message(error.name === "NotAllowedError" ? "Screen selection was cancelled or denied." : `Screen sharing failed. ${error.message}`);
        }
    } finally {
        if (current === generation) {
            changingScreen = false;
            redraw();
        }
    }
}

view.screen.onclick = () => changeScreen(async current => {
    if (screen) {
        await stopScreen();
        message("Screen capture stopped.");
        return;
    }
    const sendImmediately = connected();
    const includeAudio = view["include-share-audio"].checked;
    const capture = await navigator.mediaDevices.getDisplayMedia({
        video: { frameRate: { ideal: 20, max: 30 } },
        audio: includeAudio ? { restrictOwnAudio: true } : false,
        systemAudio: includeAudio ? "include" : "exclude",
        windowAudio: includeAudio ? "window" : "exclude",
    });
    if (generation !== current) {
        capture.getTracks().forEach(track => track.stop());
        return;
    }
    const track = capture.getVideoTracks()[0];
    if (!track) {
        capture.getTracks().forEach(item => item.stop());
        throw Error("The selected source returned no screen video.");
    }
    screen = track;
    screenAudio = includeAudio ? capture.getAudioTracks()[0] ?? null : null;
    for (const audio of capture.getAudioTracks()) {
        if (audio !== screenAudio) audio.stop();
    }
    view.preview.srcObject = new MediaStream([track]);
    const capturedAudio = screenAudio;
    capturedAudio?.addEventListener("ended", () => {
        if (screenAudio !== capturedAudio) return;
        screenAudio = null;
        if (sharing) {
            void peer?.senders.screenAudio?.replaceTrack(null).catch(() => {});
            message("Share audio stopped. Your screen is still live.");
        }
    });
    track.addEventListener("ended", () => {
        if (screen !== track) return;
        void stopScreen().catch(() => {});
        message("Screen capture stopped.");
    });
    message(screenAudio ? "Screen and audio ready to share. The preview is local."
        : includeAudio ? "The selected source provided video only." : "Screen preview is local.");
    if (sendImmediately) await transmitScreen(track);
});

view.transmit.onclick = () => changeScreen(() => transmitScreen(screen));
view.deafen.onclick = () => {
    deafened = !deafened;
    applyDeafen();
};
view["play-audio"].onclick = playPeerAudio;
view["test-speakers"].onclick = async () => {
    const context = activateAudioContext();
    if (!context) return;
    try {
        await context.resume();
        if (context !== audioContext || deafened) return;
        const tone = context.createOscillator();
        const gain = context.createGain();
        tone.frequency.value = 440;
        const now = context.currentTime;
        gain.gain.setValueAtTime(0, now);
        gain.gain.linearRampToValueAtTime(0.1, now + 0.03);
        gain.gain.linearRampToValueAtTime(0, now + 0.45);
        tone.connect(gain).connect(context.destination);
        tone.start();
        tone.stop(now + 0.46);
        tone.onended = () => { tone.disconnect(); gain.disconnect(); };
        message("Playing a short tone through your default speakers.");
    } catch (error) {
        message("Could not play the speaker test. " + error.message);
    }
};
view.leave.onclick = () => closeCall();
view.incoming.oninput = redraw;
view["network-mode"].onchange = redraw;
view.copy.onclick = async () => {
    view.outgoing.select();
    try {
        await navigator.clipboard.writeText(view.outgoing.value);
        message("Code copied.");
    } catch {
        message("Code selected. Press Ctrl+C to copy it.");
    }
};
view["audio-settings"].addEventListener("toggle", updateAudioPoll);
document.addEventListener("visibilitychange", updateAudioPoll);
window.addEventListener("call-dock-hidden", () => {
    dockVisible = false;
    updateAudioPoll();
});
window.addEventListener("call-dock-visible", () => {
    dockVisible = true;
    updateAudioPoll();
});
window.addEventListener("pagehide", () => closeCall());

if (!supported) message("This runtime cannot start a peer call.");
else if (!canCapture) message("Ready for voice. This WebView runtime does not expose screen capture.");
else message("Ready to connect. The microphone starts off.");
redraw();
