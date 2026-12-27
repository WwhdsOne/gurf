package walkpolicy

import (
	"io/fs"
	"os"
	fp "path/filepath"
)

func visit(path string, _ fs.DirEntry, err error) error {
	if err != nil {
		return err
	}
	name := fp.Clean(path)
	_, err = os.Open(name)
	return err
}

func inspect(dir string, tree fs.FS, root *os.Root) {
	_ = fp.Walk(dir, func(p string, _ fs.FileInfo, err error) error {
		_, err = os.Open(p)
		return err
	})
	_ = fp.WalkDir(dir, visit)
	_ = fs.WalkDir(tree, ".", visit)
	check := func(path string, _ fs.DirEntry, err error) error {
		_, _ = root.Open(path)
		_, _ = os.Open(dir)
		_, err = os.Open(path)
		return err
	}
	_ = fs.WalkDir(tree, ".", check)
}
