// Porta de ruído / atividade de voz. Roda na thread de áudio, então continua
// funcionando com a aba em segundo plano (onde temporizadores são limitados).
class Gate extends AudioWorkletProcessor {
  constructor() {
    super();
    this.threshold = -50; // dBFS
    this.mode = "vad"; // "vad" | "ptt" | "open"
    this.ptt = false;
    this.muted = false;
    this.gain = 0;
    this.hold = 0;
    this.speaking = false;
    this.frames = 0;
    this.port.onmessage = (e) => Object.assign(this, e.data);
  }

  process(inputs, outputs) {
    const input = inputs[0];
    const output = outputs[0];
    if (!input || !input[0]) return true;
    let sum = 0;
    for (const s of input[0]) sum += s * s;
    const db = 10 * Math.log10(sum / input[0].length + 1e-12);

    if (db > this.threshold) this.hold = Math.round(0.3 * sampleRate / 128);
    else if (this.hold > 0) this.hold--;

    const voiced = this.hold > 0;
    let open = this.mode === "open" ? true : this.mode === "ptt" ? this.ptt : voiced;
    if (this.muted) open = false;

    const target = open ? 1 : 0;
    const step = 1 / (0.008 * sampleRate); // rampa de 8 ms evita estalos
    for (let c = 0; c < output.length; c++) {
      let g = this.gain;
      const src = input[c] || input[0];
      for (let i = 0; i < output[c].length; i++) {
        g += Math.max(-step, Math.min(step, target - g));
        output[c][i] = src[i] * g;
      }
      if (c === output.length - 1) this.gain = g;
    }

    const speaking = open && (voiced || this.mode === "ptt");
    if (speaking !== this.speaking) {
      this.speaking = speaking;
      this.port.postMessage({ speaking });
    }
    // medidor de nível para a tela de configurações, ~20x por segundo
    if (++this.frames >= 18) {
      this.frames = 0;
      this.port.postMessage({ level: db });
    }
    return true;
  }
}
registerProcessor("mental-gate", Gate);
