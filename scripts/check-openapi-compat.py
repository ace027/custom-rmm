#!/usr/bin/env python3
"""Fail when HEAD's OpenAPI spec is not an additive change over BASE (REQ-15).

Usage: check-openapi-compat.py BASE.json HEAD.json

Breaking: removed path/method/response/media type/parameter/property/enum value,
changed type, a request property or parameter that becomes required, a response
property that becomes optional, fewer oneOf/anyOf variants.
Standard library only; resolves local $ref (cycle-safe).
"""
import json
import sys

METHODS = ("get", "put", "post", "delete", "options", "head", "patch", "trace")


class Checker:
    def __init__(self, base, head):
        self.docs = {"base": base, "head": head}
        self.out = []
        self.seen = set()

    def report(self, loc, why):
        self.out.append(f"BREAKING {loc}: {why}")

    def resolve(self, side, node):
        """Follow $ref chains; return (node, last ref name or None)."""
        name = None
        for _ in range(32):
            if not isinstance(node, dict) or "$ref" not in node:
                break
            ref = node["$ref"]
            name = ref.rsplit("/", 1)[-1]
            cur = self.docs[side]
            for part in ref.lstrip("#/").split("/"):
                cur = cur.get(part.replace("~1", "/").replace("~0", "~"), {}) if isinstance(cur, dict) else {}
            node = cur
        return (node if isinstance(node, dict) else {}), name

    def flat(self, side, node):
        """Resolve and merge allOf into one schema dict (properties, required)."""
        node, name = self.resolve(side, node)
        if "allOf" not in node:
            return node, name
        merged = {k: v for k, v in node.items() if k != "allOf"}
        props, req = dict(merged.get("properties", {})), list(merged.get("required", []))
        for part in node["allOf"]:
            sub, _ = self.flat(side, part)
            props.update(sub.get("properties", {}))
            req += sub.get("required", [])
            for k, v in sub.items():
                if k not in ("properties", "required"):
                    merged.setdefault(k, v)
        merged["properties"], merged["required"] = props, req
        return merged, name

    @staticmethod
    def types(s):
        t = s.get("type")
        return set(t) if isinstance(t, list) else ({t} if t else set())

    def schema(self, b, h, loc, mode):
        key = (json.dumps(b, sort_keys=True), json.dumps(h, sort_keys=True), mode)
        if key in self.seen:  # $ref cycle or already compared in this operation
            return
        self.seen.add(key)
        bs, bname = self.flat("base", b)
        hs, _ = self.flat("head", h)
        bt, ht = self.types(bs), self.types(hs)
        if bt and ht:
            # response may only narrow its types (non-nullable ok); request only widen
            bad = (ht - bt) if mode == "resp" else (bt - ht)
            if bad:
                self.report(loc, f"type changed from {sorted(bt)} to {sorted(ht)}")
        if "enum" in bs and "enum" in hs:
            for v in bs["enum"]:
                if v not in hs["enum"]:
                    where = f"enum {bname} value {v}" if bname else f"{loc} enum value {v}"
                    self.report(where, "enum value removed")
        for kw in ("oneOf", "anyOf"):
            if kw not in bs:
                continue
            hv = hs.get(kw, [])
            if len(hv) < len(bs[kw]):
                self.report(loc, f"{kw} variant removed")
            # pair variants by $ref name, else by type, else by index; recurse into each pair
            vkey = lambda v, i: v.get("$ref") or json.dumps(v.get("type")) if isinstance(v, dict) and (v.get("$ref") or v.get("type")) else i
            hmap = {vkey(v, i): v for i, v in enumerate(hv)}
            for i, bv in enumerate(bs[kw]):
                k = vkey(bv, i)
                if k in hmap:
                    self.schema(bv, hmap[k], f"{loc}<{kw}:{k}>", mode)
                else:
                    self.report(loc, f"{kw} variant {k} removed or changed")
        bp, hp = bs.get("properties", {}), hs.get("properties", {})
        breq, hreq = set(bs.get("required", [])), set(hs.get("required", []))
        for p, sub in bp.items():
            if p not in hp:
                self.report(f"{loc}.{p}", "property removed")
                continue
            if mode == "resp" and p in breq and p not in hreq:
                self.report(f"{loc}.{p}", "response property became optional")
            self.schema(sub, hp[p], f"{loc}.{p}", mode)
        if mode == "req":
            for p in sorted(hreq - breq):
                self.report(f"{loc}.{p}", "request property became required")
        if "items" in bs and "items" in hs:
            self.schema(bs["items"], hs["items"], f"{loc}[]", mode)
        ba, ha = bs.get("additionalProperties"), hs.get("additionalProperties")
        if isinstance(ba, dict) and isinstance(ha, dict):
            self.schema(ba, ha, f"{loc}{{}}", mode)

    def params(self, side, path_item, op):
        out = {}
        for p in path_item.get("parameters", []) + op.get("parameters", []):
            p, _ = self.resolve(side, p)
            out[(p.get("name"), p.get("in"))] = p
        return out

    def operation(self, label, bpi, bop, hpi, hop):
        self.seen = set()
        bparams, hparams = self.params("base", bpi, bop), self.params("head", hpi, hop)
        for k, bp in bparams.items():
            loc = f"{label} parameter {k[0]} ({k[1]})"
            if k not in hparams:
                self.report(loc, "parameter removed")
                continue
            if hparams[k].get("required") and not bp.get("required"):
                self.report(loc, "parameter became required")
            self.schema(bp.get("schema", {}), hparams[k].get("schema", {}), loc, "req")
        for k, hp in hparams.items():
            if k not in bparams and hp.get("required"):
                self.report(f"{label} parameter {k[0]} ({k[1]})", "new required parameter")
        brb, _ = self.resolve("base", bop.get("requestBody", {}))
        hrb, _ = self.resolve("head", hop.get("requestBody", {}))
        if hrb.get("required") and not brb.get("required"):
            self.report(f"{label} request", "request body became required")
        for mt, bm in brb.get("content", {}).items():
            if mt not in hrb.get("content", {}):
                self.report(f"{label} request", f"media type {mt} removed")
            else:
                self.schema(bm.get("schema", {}), hrb["content"][mt].get("schema", {}), f"{label} request", "req")
        for code, br in bop.get("responses", {}).items():
            br, _ = self.resolve("base", br)
            hr = hop.get("responses", {}).get(code)
            loc = f"{label} response {code}"
            if hr is None:
                self.report(loc, "response removed")
                continue
            hr, _ = self.resolve("head", hr)
            for mt, bm in br.get("content", {}).items():
                if mt not in hr.get("content", {}):
                    self.report(loc, f"media type {mt} removed")
                else:
                    self.schema(bm.get("schema", {}), hr["content"][mt].get("schema", {}), loc, "resp")

    def run(self):
        bpaths, hpaths = self.docs["base"].get("paths", {}), self.docs["head"].get("paths", {})
        for path, bpi in bpaths.items():
            hpi = hpaths.get(path)
            for m in METHODS:
                if m not in bpi:
                    continue
                label = f"{m.upper()} {path}"
                if hpi is None or m not in hpi:
                    self.report(label, "removed")
                else:
                    self.operation(label, bpi, bpi[m], hpi, hpi[m])
        return len(bpaths)


def main(argv):
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    docs = []
    for f in argv[1:]:
        with open(f, encoding="utf-8") as fh:
            docs.append(json.load(fh))
    c = Checker(*docs)
    n = c.run()
    if c.out:
        print("\n".join(dict.fromkeys(c.out)))
        return 1
    print(f"openapi: additive-only ({n} paths)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
