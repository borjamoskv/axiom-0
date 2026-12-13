# Appended only to the compiler's copy of the verification driver.
def issue():
    parser = argparse.ArgumentParser(prog="micro-axiom-0 --certify", allow_abbrev=False)
    parser.add_argument("output", type=Path)
    parser.add_argument("--delta", type=int, nargs=3, metavar=("INDEX", "MIN", "MAX"))
    args = parser.parse_args()
    if os.path.lexists(args.output):
        raise ValueError("output already exists")

    def frame():
        size = sys.stdin.buffer.read(8)
        if len(size) != 8:
            raise ValueError("missing compiler data")
        n = int.from_bytes(size, "big")
        if n > MAX_BYTES:
            raise ValueError("oversized compiler data")
        data = sys.stdin.buffer.read(n)
        if len(data) != n:
            raise ValueError("truncated compiler data")
        return data

    model = frame()
    obj = {"format": FORMAT, "source": frame().decode(), "signature": frame().decode(),
           "c99": frame().decode(), "delta": args.delta}
    if sys.stdin.buffer.read(1):
        raise ValueError("unexpected compiler data")
    blob = encode(obj)
    report = checked(model, blob, load_record(blob), [])
    publish(args.output, blob)
    print("ISSUED", args.output)
    show(report, False)


sys.exit(entry(issue))
