// Package archivepolicy contains source-only examples for a lint rule.
package archivepolicy

import (
	tarfile "archive/tar"
	"archive/zip"
	"path"
	fp "path/filepath"
)

type Item struct{ Name string }

func Labels(z *zip.File, h *tarfile.Header, item *Item, plain zip.File) {
	_ = fp.Join("zip", z.Name)
	_ = path.Join(h.Name, "label")
	_ = path.Join("metadata", z.Comment, h.Name)
	_ = fp.Join("links", h.Linkname)
	name := z.Name
	_ = fp.Join("entry", name)
	other, second := item.Name, h.Name
	_ = path.Join(other, second)
	_ = fp.Join("plain", other)
	_ = path.Join("plain", plain.Name)
	_ = fp.Join("local", item.Name)
	_ = fp.Join("base", fp.Base(z.Name))
	_ = fp.Join("header", z.FileHeader.Name)
	var copied = z.Name
	_ = fp.Join("copy", copied)
	{
		name := item.Name
		_ = fp.Join("inner", name)
	}
	_ = fp.Join("outer", name)
}

func List(zr *zip.Reader, tr *tarfile.Reader) {
	for _, entry := range zr.File {
		_ = fp.Join("list", entry.Name)
		label := entry.Name
		_ = path.Join("list", label)
	}
	_ = fp.Join("first", zr.File[0].Name)
	header, err := tr.Next()
	if err == nil {
		_ = path.Join("next", header.Name)
	}
}
