"""Execute the original assertion expressions and bindings on synthetic operands."""

from decimal import Decimal as D
from decimal import localcontext
from xml.etree import ElementTree as E


def prepare(s, work):
    with localcontext() as ctx:
        ctx.prec = 100
        sch = E.fromstring(s)
        ns = {n.attrib["prefix"]: n.attrib["uri"] for n in sch.findall("{*}ns")}
        x = "{http://www.w3.org/1999/XSL/Transform}"
        E.register_namespace("xsl", x[1:-1])
        root = E.Element(
            x + "stylesheet", version="2.0", **{"xmlns:" + k: v for k, v in ns.items()}
        )
        root.append(sch.find(x + 'function[@name="u:slack"]'))
        E.SubElement(root, x + "output", method="text")
        tpl = E.SubElement(root, x + "template", match="/")
        for id, element, exp in [
            (
                "R040",
                "cac:AllowanceCharge",
                "(xs:decimal(cbc:BaseAmount) * xs:decimal(cbc:MultiplierFactorNumeric)) div 100",
            ),
            (
                "R120",
                "cac:InvoiceLine",
                "($quantity * ($priceAmount div $baseQuantity)) + $chargesTotal - $allowancesTotal",
            ),
        ]:
            a = sch.find('.//{*}assert[@id="PEPPOL-EN16931-' + id + '"]')
            rule = next(r for r in sch.findall(".//{*}rule") if a in list(r))
            loop = E.SubElement(
                tpl, x + "for-each", select="ubl-invoice:Invoice/" + element
            )
            for l in rule.findall("{*}let"):
                E.SubElement(
                    loop, x + "variable", name=l.get("name"), select=l.get("value")
                )
            E.SubElement(
                loop,
                x + "value-of",
                select="concat('"
                + id
                + " ', @tag, ' ', "
                + exp
                + ", ' ', "
                + a.get("test")
                + ", codepoints-to-string(10))",
            )
        E.ElementTree(root).write(work / "assertions.xsl", encoding="utf-8")
        r = E.Element("{" + ns["ubl-invoice"] + "}Invoice")

        def add(p, name, v=None, **kwargs):
            prefix, local = name.split(":")
            n = E.SubElement(p, "{" + ns[prefix] + "}" + local, **kwargs)
            if v is not None:
                n.text = str(v)
            return n

        for tag, d in [
            ("below", -D("1e-28")),
            ("equal", 0),
            ("above", D("1e-28")),
            ("far", D("0.01")),
        ]:
            val = D(1) + d
            a = add(r, "cac:AllowanceCharge", tag=tag)
            for name, n in [
                ("Amount", 0),
                ("BaseAmount", 2),
                ("MultiplierFactorNumeric", val),
            ]:
                add(a, "cbc:" + name, n)
            a = add(r, "cac:InvoiceLine", tag=tag)
            add(a, "cbc:LineExtensionAmount", 0)
            add(a, "cbc:InvoicedQuantity", "0.02")
            p = add(a, "cac:Price")
            add(p, "cbc:PriceAmount", val)
            add(p, "cbc:BaseQuantity", 1)
        for tag, q, v, b in [
            ("third", "0.06", 1, 3),
            ("two-thirds", "0.03", 2, 3),
            ("negative", "-0.03", 2, 3),
            ("high", "0.01", 6, 3),
        ]:
            a = add(r, "cac:InvoiceLine", tag=tag)
            add(a, "cbc:LineExtensionAmount", 0)
            add(a, "cbc:InvoicedQuantity", q)
            p = add(a, "cac:Price")
            add(p, "cbc:PriceAmount", v)
            add(p, "cbc:BaseQuantity", b)
        E.ElementTree(r).write(work / "operands.xml", encoding="utf-8")
