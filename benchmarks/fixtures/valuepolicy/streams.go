package valuepolicy

import (
	archive "archive/zip"
	"compress/bzip2"
	"compress/flate"
	g "compress/gzip"
	stream "io"
)

func copySample(in stream.Reader, dst stream.Writer) {
	r, _ := g.NewReader(in)
	defer r.Close()
	stream.Copy(dst, r)
	stream.CopyN(dst, r, 1024)
	stream.Copy(dst, stream.LimitReader(r, 1024))
	dec := flate.NewReader(in)
	defer dec.Close()
	stream.CopyBuffer(dst, dec, nil)
	reader := bzip2.NewReader(in)
	stream.Copy(dst, reader)
	stream.Copy(dst, reader) // #nosec G110
	{
		r := in
		stream.Copy(dst, r)
	}
	stream.Copy(dst, in)
}

func entry(file *archive.File, out stream.Writer) {
	body, err := file.Open()
	if err != nil {
		return
	}
	defer body.Close()
	stream.Copy(out, body)
	stream.CopyN(out, body, 256)
}
