package main

import (
	"bytes"
	"encoding/binary"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"math"
	"os"
	"path/filepath"

	"github.com/tc-hib/winres"
	"github.com/tc-hib/winres/version"
)

func main() {
	if len(os.Args) != 4 {
		fmt.Fprintf(os.Stderr, "usage: genwinres <out.ico> <out.syso> <web.png>\n")
		os.Exit(1)
	}
	icoPath := os.Args[1]
	sysoPath := os.Args[2]

	sizes := []int{256, 128, 96, 64, 56, 48, 40, 36, 32, 28, 24, 20, 16}
	pngs := make([][]byte, 0, len(sizes))
	imgs := make([]image.Image, 0, len(sizes))

	for _, sz := range sizes {
		img := renderAppIcon(sz)
		imgs = append(imgs, img)
		var buf bytes.Buffer
		if err := png.Encode(&buf, img); err != nil {
			panic(err)
		}
		pngs = append(pngs, buf.Bytes())
	}

	if err := os.MkdirAll(filepath.Dir(icoPath), 0o755); err != nil {
		panic(err)
	}
	if err := writeICO(icoPath, sizes, pngs); err != nil {
		panic(err)
	}
	if err := os.WriteFile(os.Args[3], pngs[0], 0o644); err != nil {
		panic(err)
	}

	// Build Windows PE resource set (.syso)
	rs := &winres.ResourceSet{}

	icon, err := winres.NewIconFromImages(imgs)
	if err != nil {
		panic(err)
	}
	if err := rs.SetIcon(winres.ID(1), icon); err != nil {
		panic(err)
	}

	rs.SetManifest(winres.AppManifest{
		Identity: winres.AssemblyIdentity{
			Name:    "SSHTunnelManager",
			Version: [4]uint16{1, 0, 0, 0},
		},
		Description:                  "SSH Tunnel Manager for Windows",
		DPIAwareness:                 winres.DPIPerMonitorV2,
		UseCommonControlsV6:          true,
		HighResolutionScrollingAware: true,
		LongPathAware:                true,
		DisableWindowFiltering:       true,
		Compatibility:                winres.Win10AndAbove,
		ExecutionLevel:               winres.AsInvoker,
		UIAccess:                     false,
	})

	vi := version.Info{
		FileVersion:    [4]uint16{1, 0, 0, 0},
		ProductVersion: [4]uint16{1, 0, 0, 0},
	}
	_ = vi.Set(version.LangDefault, version.CompanyName, "SSH Tunnel Manager")
	_ = vi.Set(version.LangDefault, version.FileDescription, "SSH Tunnel Manager")
	_ = vi.Set(version.LangDefault, version.FileVersion, "1.0.0.0")
	_ = vi.Set(version.LangDefault, version.InternalName, "SSHTunnelManager")
	_ = vi.Set(version.LangDefault, version.OriginalFilename, "SSHTunnelManager.exe")
	_ = vi.Set(version.LangDefault, version.ProductName, "SSH Tunnel Manager")
	_ = vi.Set(version.LangDefault, version.ProductVersion, "1.0.0")
	rs.SetVersionInfo(vi)

	out, err := os.Create(sysoPath)
	if err != nil {
		panic(err)
	}
	defer out.Close()

	if err := rs.WriteObject(out, winres.ArchAMD64); err != nil {
		panic(err)
	}
	fmt.Printf("Generated %s and %s successfully.\n", icoPath, sysoPath)
}

// writeICO encodes modern PNG-compressed multi-resolution Windows ICO.
func writeICO(path string, sizes []int, pngs [][]byte) error {
	var buf bytes.Buffer
	// ICONDIR
	_ = binary.Write(&buf, binary.LittleEndian, uint16(0))
	_ = binary.Write(&buf, binary.LittleEndian, uint16(1))
	_ = binary.Write(&buf, binary.LittleEndian, uint16(len(sizes)))

	offset := uint32(6 + 16*len(sizes))
	for i, sz := range sizes {
		w := uint8(sz)
		h := uint8(sz)
		if sz >= 256 {
			w, h = 0, 0
		}
		buf.WriteByte(w)
		buf.WriteByte(h)
		buf.WriteByte(0)
		buf.WriteByte(0)
		_ = binary.Write(&buf, binary.LittleEndian, uint16(1))
		_ = binary.Write(&buf, binary.LittleEndian, uint16(32))
		_ = binary.Write(&buf, binary.LittleEndian, uint32(len(pngs[i])))
		_ = binary.Write(&buf, binary.LittleEndian, offset)
		offset += uint32(len(pngs[i]))
	}
	for _, p := range pngs {
		buf.Write(p)
	}
	return os.WriteFile(path, buf.Bytes(), 0o644)
}

// renderAppIcon renders a crisp 4x supersampled Apple-style squircle icon matching our SVG brand mark.
func renderAppIcon(size int) *image.NRGBA {
	img := image.NewNRGBA(image.Rect(0, 0, size, size))
	const ss = 4 // 4x4 supersampling for silky anti-aliasing
	invN := 1.0 / float64(size)

	for py := 0; py < size; py++ {
		for px := 0; px < size; px++ {
			var ar, ag, ab, aa float64
			for sy := 0; sy < ss; sy++ {
				for sx := 0; sx < ss; sx++ {
					u := (float64(px) + (float64(sx)+0.5)/ss) * invN
					v := (float64(py) + (float64(sy)+0.5)/ss) * invN
					r, g, b, a := sampleIcon(u, v)
					ar += r * a
					ag += g * a
					ab += b * a
					aa += a
				}
			}
			n := float64(ss * ss)
			aa /= n
			if aa <= 0.001 {
				continue
			}
			r := clamp8((ar / n) / aa * 255.0)
			g := clamp8((ag / n) / aa * 255.0)
			b := clamp8((ab / n) / aa * 255.0)
			a := clamp8(aa * 255.0)
			img.SetNRGBA(px, py, color.NRGBA{R: r, G: g, B: b, A: a})
		}
	}
	return img
}

func sampleIcon(u, v float64) (float64, float64, float64, float64) {
	// Normalized coordinates [-1, 1] for Apple-like squircle (superellipse n=4.6)
	cx := (u - 0.5) * 2.0
	cy := (v - 0.5) * 2.0
	const margin = 0.90
	const n = 4.6
	sx := math.Abs(cx) / margin
	sy := math.Abs(cy) / margin
	if math.Pow(sx, n)+math.Pow(sy, n) > 1.0 {
		return 0, 0, 0, 0
	}

	horizontal := math.Abs(u - 0.5)
	archDistance := math.Abs(math.Hypot(horizontal, math.Min(v-0.50, 0)) - 0.217)
	arch := math.Hypot(archDistance, math.Max(v-0.676, 0)) <= 0.048
	road := v >= 0.525 && v <= 0.735 && horizontal <= 0.019+(v-0.525)*0.29
	if arch || road {
		return 1, 1, 1, 1
	}
	blend := 0.22*u + 0.78*v
	return lerp(0.18, 0.17, blend), lerp(0.66, 0.28, blend), lerp(0.98, 0.81, blend), 1
}

func lerp(a, b, t float64) float64 {
	return a + (b-a)*t
}

func clamp8(v float64) uint8 {
	if v <= 0 {
		return 0
	}
	if v >= 255 {
		return 255
	}
	return uint8(v + 0.5)
}
