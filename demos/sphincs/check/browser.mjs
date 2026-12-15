import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { isAbsolute } from 'node:path';
import { stdin, stdout } from 'node:process';

async function* readFrames() {
  let frame = Buffer.alloc(4);
  let used = 0;
  for await (const chunk of stdin) {
    let offset = 0;
    while (offset < chunk.length) {
      const size = Math.min(frame.length - used, chunk.length - offset);
      chunk.copy(frame, used, offset, offset + size);
      used += size;
      offset += size;
      if (used < frame.length) continue;
      if (frame.length === 4) {
        const count = frame.readUInt32LE();
        if (count < 1 || count > 16384) throw new Error(`Invalid frame count ${count}`);
        const fullFrame = Buffer.allocUnsafe(4 + count * 200);
        frame.copy(fullFrame);
        frame = fullFrame;
      } else {
        yield frame;
        frame = Buffer.alloc(4);
        used = 0;
      }
    }
  }
  if (used !== 0) throw new Error('Truncated input frame');
}

async function initializeWebGPU(code) {
  const adapter = await navigator.gpu?.requestAdapter({ forceFallbackAdapter: true });
  if (!adapter) throw new Error('No WebGPU fallback adapter');
  const { vendor, architecture, device: deviceName, description, isFallbackAdapter } = adapter.info;
  if (architecture !== 'swiftshader' || !isFallbackAdapter) {
    throw new Error(`Expected SwiftShader fallback adapter, got ${vendor} ${architecture}`);
  }

  const device = await adapter.requestDevice();
  let deviceFailure;
  device.lost.then(info => { deviceFailure = `WebGPU device lost (${info.reason}) ${info.message}`; });
  device.addEventListener('uncapturederror', event => {
    deviceFailure = event.error.message;
  });

  async function checked(operation) {
    if (deviceFailure) throw new Error(deviceFailure);
    const filters = ['internal', 'out-of-memory', 'validation'];
    for (const filter of filters) device.pushErrorScope(filter);
    let result;
    let errors;
    try {
      result = await operation();
    } finally {
      errors = await Promise.all(filters.map(() => device.popErrorScope()));
    }
    const messages = errors.filter(Boolean).map(error => error.message);
    if (deviceFailure) messages.push(deviceFailure);
    if (messages.length) throw new Error(messages.join('\n'));
    return result;
  }

  const pipeline = await checked(async () => {
    const module = device.createShaderModule({ code });
    const { messages } = await module.getCompilationInfo();
    const errors = messages.filter(message => message.type === 'error');
    if (errors.length) {
      throw new Error(errors.map(error => `${error.lineNum}:${error.linePos} ${error.message}`).join('\n'));
    }
    return device.createComputePipelineAsync({
      layout: 'auto',
      compute: { module, entryPoint: 'main' },
    });
  });

  globalThis.dispatchFrame = (encodedFrame, count) => checked(async () => {
    const frame = Uint8Array.fromBase64(encodedFrame);
    const outputSize = count * 200;
    const buffers = [];
    function buffer(size, usage) {
      const result = device.createBuffer({ size, usage });
      buffers.push(result);
      return result;
    }

    try {
      const input = buffer(frame.byteLength, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST);
      const output = buffer(outputSize, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC);
      const status = buffer(4, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST);
      const readback = buffer(outputSize + 4, GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST);
      device.queue.writeBuffer(input, 0, frame);
      device.queue.writeBuffer(status, 0, new Uint32Array(1));

      const encoder = device.createCommandEncoder();
      const pass = encoder.beginComputePass();
      pass.setPipeline(pipeline);
      pass.setBindGroup(0, device.createBindGroup({
        layout: pipeline.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: input } },
          { binding: 1, resource: { buffer: output } },
        ],
      }));
      pass.setBindGroup(1, device.createBindGroup({
        layout: pipeline.getBindGroupLayout(1),
        entries: [{ binding: 0, resource: { buffer: status } }],
      }));
      pass.dispatchWorkgroups(Math.ceil(count / 64));
      pass.end();
      encoder.copyBufferToBuffer(output, 0, readback, 0, outputSize);
      encoder.copyBufferToBuffer(status, 0, readback, outputSize, 4);
      device.queue.submit([encoder.finish()]);
      await readback.mapAsync(GPUMapMode.READ);

      const data = readback.getMappedRange();
      const code = new DataView(data).getUint32(outputSize, true);
      if (code !== 0) throw new Error(`Nonzero shader status ${code}`);
      return new Uint8Array(data, 0, outputSize).toBase64();
    } finally {
      for (const result of buffers) result.destroy();
    }
  });

  return { vendor, architecture, device: deviceName, description, isFallbackAdapter };
}

async function main() {
  const [shaderPath] = process.argv.slice(2);
  if (process.argv.length !== 3) throw new Error('Usage: node demos/sphincs/check/browser.mjs path/to/emitted.wgsl');
  const playwrightPath = process.env.PLAYWRIGHT_CORE;
  if (!isAbsolute(playwrightPath ?? '')) throw new Error('Set PLAYWRIGHT_CORE to an absolute module path');
  const { chromium } = createRequire(import.meta.url)(playwrightPath);
  const code = await readFile(shaderPath, 'utf8');
  const executablePath = execFileSync('sh', ['-c', 'command -v chromium'], { encoding: 'utf8' }).trim();
  const browser = await chromium.launch({
    executablePath,
    headless: true,
    args: ['--enable-unsafe-webgpu', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
  });

  try {
    const page = await browser.newPage({ serviceWorkers: 'block' });
    const url = 'http://localhost/';
    await page.route('**/*', route => route.request().url() === url
      ? route.fulfill({ contentType: 'text/html', body: '' })
      : route.abort());
    await page.goto(url);
    const adapter = await page.evaluate(initializeWebGPU, code);
    console.error(`WebGPU adapter ${JSON.stringify(adapter)}`);

    let batch = 0;
    for await (const frame of readFrames()) {
      const count = frame.readUInt32LE();
      const result = await page.evaluate(
        ({ data, count }) => globalThis.dispatchFrame(data, count),
        { data: frame.toString('base64'), count },
      );
      const output = Buffer.from(result, 'base64');
      if (output.length !== count * 200) throw new Error('Invalid WebGPU output length');
      await new Promise((resolve, reject) => {
        stdout.write(output, error => error ? reject(error) : resolve());
      });
      console.error(`Batch ${++batch} count ${count}`);
    }
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
