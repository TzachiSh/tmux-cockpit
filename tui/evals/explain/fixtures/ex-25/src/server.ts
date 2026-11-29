import { createServer } from "node:http";
import { renderCart } from "./cart/render";
import { loadCart } from "./cart/store";

const port = Number(process.env.PORT ?? 3000);

createServer(async (req, res) => {
  if (req.url === "/cart") {
    const lines = await loadCart(req);
    res.setHeader("content-type", "text/plain; charset=utf-8");
    res.end(renderCart(lines));
    return;
  }
  res.statusCode = 404;
  res.end("not found");
}).listen(port, () => console.log(`storefront listening on :${port}`));
