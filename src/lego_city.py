"""Switch Studio adapter for the user-supplied LCU EU 1.0.3 reference table."""
import bisect
import hashlib
from pathlib import Path
import sys

HASHES = {
    'cf65ba2016505d83b9a0622704521651566b87510e60ebe0d4413546f2ea59c1',
    'e9cdda9d68e30ce797c6cdf32a71ef8fe1eab269e4280a21cd5acd27611d70c8',
}
TABLE = 'c8e7dcb20caad9a3dd89671d3d65df4a4c3038fa7e9c1b1e5cb4c3273324d224'

def merge(module, table):
    if hashlib.sha256(table).hexdigest() != TABLE:
        raise ValueError('LEGO City function table changed. Restore the installed version.')
    # Keep the original exception/unwind boundaries authoritative. Add only starts
    # outside those ranges. SwitchRecomp adds the actual module base later.
    ranges = sorted(module.fde)
    starts = [a for a, n in ranges]
    lower, size = module.text
    added = set()
    for row in table.decode('utf-8').splitlines():
        address, length, _ = row.split('\t', 2)
        offset, length = int(address, 16), int(length)
        if offset%4 or length<=0 or offset<lower or offset+length>lower+size:
            raise ValueError('LEGO City reference does not fit the main text segment.')
        pos = bisect.bisect_right(starts, offset)-1
        if pos>=0 and offset < sum(ranges[pos]):
            continue
        added.add(offset)
    added.difference_update(module.funcs)
    module.funcs.update(added)
    return len(added)

def run():
    # The explicit Studio command selects this adapter only after the executable
    # matches. Check it again here before the loader parses the game.
    script=Path(sys.argv.pop(1))
    table=Path(sys.argv.pop(1))
    sys.argv[0]=str(script)
    sys.path.insert(0,str(script.parent))
    import switchrecomp
    loader=switchrecomp.nxloader
    load=loader.load_program
    def with_reference(entry):
        src=Path(loader.find_exefs(entry))/'main'
        if hashlib.sha256(src.read_bytes()).hexdigest() not in HASHES:
            raise ValueError('LEGO City EU 1.0.3 verification failed.')
        mods, meta, romfs=load(entry)
        main=next(m for m in mods if m.name=='main')
        count=merge(main,table.read_bytes())
        print(f'LEGO City Undercover EU 1.0.3 verified. Added {count} function starts.')
        return mods,meta,romfs
    loader.load_program=with_reference
    switchrecomp.main()

if __name__=='__main__':
    run()
