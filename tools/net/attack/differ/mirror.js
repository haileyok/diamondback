// What `mirror.rs` does, by Node's own parser.
const http = require("http");
const hex = (it) => Buffer.from(it, "latin1").toString("hex") + ".";
const server = http.createServer({ requestTimeout: 1000, headersTimeout: 1000, connectionsCheckingInterval: 300 }, (request, response) => {
  const pieces = [];
  request.on("data", (it) => pieces.push(it));
  request.on("error", () => {});
  request.on("end", () => {
    const fields = [];
    for (let i = 0; i < request.rawHeaders.length; i += 2) {
      const name = request.rawHeaders[i].toLowerCase();
      if (name.startsWith("x-")) fields.push(hex(name) + "=" + hex(request.rawHeaders[i + 1]));
    }
    fields.sort();
    const known = ["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS", "PATCH"].includes(request.method);
    const read = [known ? request.method : "OTHER", hex(request.url), hex(request.headers.host || ""), Buffer.concat(pieces).toString("hex") + ".", fields.join(",")];
    response.setHeader("X-Read", read.join(" "));
    response.end("read");
  });
});
// The answers to the requests before the broken one go first.
server.on("clientError", (error, socket) => setTimeout(() => socket.end("HTTP/1.1 400 " + error.code + "\r\n\r\n"), 60));
server.listen(0, "127.0.0.1", () => console.log("127.0.0.1:" + server.address().port));
process.stdin.on("data", () => {}).on("end", () => process.exit(0));
