"""Generate minimal empty OOXML fixtures for Windows ShellNew (stdlib only)."""
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED
import xml.etree.ElementTree as ET
ROOT = Path(__file__).resolve().parents[1] / 'assets' / 'templates'
REL = 'http://schemas.openxmlformats.org/package/2006/relationships'
OFF = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships'
def build(ext, part, kind, xml, extra):
    parts = {part: xml, **extra}
    overrides = ''.join(f'<Override PartName="/{p}" ContentType="{t}"/>' for p,t in kind.items())
    parts['[Content_Types].xml'] = f'<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{overrides}</Types>'
    parts['_rels/.rels'] = f'<Relationships xmlns="{REL}"><Relationship Id="rId1" Type="{OFF}/officeDocument" Target="{part}"/></Relationships>'
    with ZipFile(ROOT / f'blank.{ext}', 'w', ZIP_DEFLATED) as z:
        for name, content in parts.items():
            ET.fromstring(content)
            z.writestr(name, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + content)
    with ZipFile(ROOT / f'blank.{ext}') as z:
        assert z.testzip() is None
build('docx', 'word/document.xml', {'word/document.xml':'application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml'}, '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>', {})
build('xlsx', 'xl/workbook.xml', {'xl/workbook.xml':'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml','xl/worksheets/sheet1.xml':'application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml'}, f'<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{OFF}"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>', {'xl/_rels/workbook.xml.rels':f'<Relationships xmlns="{REL}"><Relationship Id="rId1" Type="{OFF}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>', 'xl/worksheets/sheet1.xml':'<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>'})
build('pptx', 'ppt/presentation.xml', {'ppt/presentation.xml':'application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml'}, '<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>', {})
print('Created and XML/ZIP-validated three blank templates (PPTX has zero slides).')
