"""Render the canonical n× geometry in both platform icon palettes."""
from pathlib import Path
import shutil
import subprocess
ROOT = Path(__file__).resolve().parents[1]

def build_mobile(raster, square_raster):
    from PIL import Image
    with Image.open(raster) as rendered:
        mark = rendered.convert('RGBA')
    with Image.open(square_raster) as rendered:
        square = rendered.convert('RGBA')
    for size in (32, 180, 192, 512):
        inner = round(size * .8)
        inset = (size - inner) // 2
        # The system applies its own mask. The canonical mark is scaled as a
        # unit, then composited onto the same dark fill up to every edge.
        icon = Image.new('RGBA', (size, size), '#171717' if size > 32 else (0, 0, 0, 0))
        source = square if size > 32 else mark
        icon.alpha_composite(source.resize((inner, inner), Image.Resampling.LANCZOS), (inset, inset))
        (icon.convert('RGB') if size > 32 else icon).save(
            ROOT / f'src/ui/remote-mobile/nx-icon-{size}.png')

def build(output=None):
    from PIL import Image
    folder = ROOT / '_wip/icon-render'
    folder.mkdir(parents=True, exist_ok=True)
    render = ['powershell.exe', '-NoProfile', '-Sta', '-ExecutionPolicy', 'Bypass',
              '-File', str(ROOT/'tools/render_mark.ps1'), '-Source', str(ROOT/'src/assets/nx-mark.svg')]
    for theme in ('dark', 'light'):
        raster = folder / f'nx-{theme}.png'
        subprocess.run([*render, '-Output', str(raster), '-Theme', theme], check=True)
        with Image.open(raster) as rendered:
            image = rendered.convert('RGBA')
        if theme == 'dark':
            square = folder / 'nx-square.png'
            subprocess.run([*render, '-Output', str(square), '-Square'], check=True)
            build_mobile(raster, square)
        image.save(ROOT/f'src/assets/nx-{theme}.ico', format='ICO',
                   sizes=[(n,n) for n in (16,20,24,32,40,48,64,128,256)])
        image.resize((256,256), Image.Resampling.LANCZOS).save(ROOT/f'docs/images/nx-mark-{theme}.png')
    result = Path(output or ROOT/'src/assets/nx.ico')
    shutil.copy2(ROOT/'src/assets/nx-dark.ico', result)
    shutil.copy2(ROOT/'docs/images/nx-mark-dark.png', ROOT/'docs/images/nx-mark.png')
    return result

if __name__ == '__main__':
    print(build())
