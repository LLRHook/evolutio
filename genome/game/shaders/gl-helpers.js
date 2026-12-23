// Small WebGL2 shader compilation, program linking, and instanced VAO helpers.
// Safe to change: add new attribute layouts when adding custom render passes.

export function compileShader(gl, type, src) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, src);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    throw new Error("WebGL2 shader compile failed: " + gl.getShaderInfoLog(shader));
  }
  return shader;
}

export function createProgram(gl, vsSrc, fsSrc) {
  const prog = gl.createProgram();
  gl.attachShader(prog, compileShader(gl, gl.VERTEX_SHADER, vsSrc));
  gl.attachShader(prog, compileShader(gl, gl.FRAGMENT_SHADER, fsSrc));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    throw new Error("WebGL2 program link failed: " + gl.getProgramInfoLog(prog));
  }
  return prog;
}

export function createInstancedVao(gl, byteLength, vec4Count) {
  const vb = gl.createBuffer();
  const vao = gl.createVertexArray();
  const stride = vec4Count * 16;
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, vb);
  gl.bufferData(gl.ARRAY_BUFFER, byteLength, gl.DYNAMIC_DRAW);
  for (let loc = 0; loc < vec4Count; loc++) {
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 4, gl.FLOAT, false, stride, loc * 16);
    gl.vertexAttribDivisor(loc, 1);
  }
  gl.bindVertexArray(null);
  return { vb, vao };
}
