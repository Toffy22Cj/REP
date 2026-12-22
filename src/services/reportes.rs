use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::EstadoNota;
use crate::services::notas::{Boletin, PeriodoResumen, Planilla};
use rust_xlsxwriter::{Color, Format, FormatAlign, Workbook};

// =========================================================================
// Motor PDF 1.4 puro en Rust (sin dependencias C ni fuentes externas .ttf)
// Soporta WinAnsiEncoding (tildes, ñ, ·, —), tablas multipágina,
// colores corporativos RGB (79,70,229 / 241,245,249 / 185,28,28),
// orientación Letter Portrait y Letter Landscape.
// =========================================================================

const PRIMARY_RGB: (f32, f32, f32) = (79.0 / 255.0, 70.0 / 255.0, 229.0 / 255.0);
const GRAY_BG: (f32, f32, f32) = (241.0 / 255.0, 245.0 / 255.0, 249.0 / 255.0);
const RED_RGB: (f32, f32, f32) = (185.0 / 255.0, 28.0 / 255.0, 28.0 / 255.0);
const MUTED_RGB: (f32, f32, f32) = (100.0 / 255.0, 116.0 / 255.0, 139.0 / 255.0);
const DARK_RGB: (f32, f32, f32) = (15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0);

struct PdfDoc {
    width: f32,
    height: f32,
    margin: f32,
    y: f32,
    pages: Vec<Vec<u8>>,
    current: Vec<u8>,
}

impl PdfDoc {
    fn new(landscape: bool, margin: f32) -> Self {
        let (width, height) = if landscape {
            (792.0, 612.0)
        } else {
            (612.0, 792.0)
        };
        Self {
            width,
            height,
            margin,
            y: height - margin,
            pages: Vec::new(),
            current: Vec::new(),
        }
    }

    fn content_width(&self) -> f32 {
        self.width - 2.0 * self.margin
    }

    fn ensure_space(&mut self, needed: f32) {
        if self.y - needed < self.margin {
            let finished = std::mem::take(&mut self.current);
            self.pages.push(finished);
            self.y = self.height - self.margin;
        }
    }

    fn draw_line_text(&mut self, text: &str, size: f32, bold: bool, rgb: (f32, f32, f32), gap: f32) {
        self.ensure_space(size + gap);
        let font = if bold { "/F2" } else { "/F1" };
        let y_pos = self.y - size;
        let encoded = encode_pdf_string(text);
        let cmd = format!(
            "BT {:.3} {:.3} {:.3} rg {} {:.1} Tf {:.2} {:.2} Td ({}) Tj ET\n",
            rgb.0, rgb.1, rgb.2, font, size, self.margin, y_pos, encoded
        );
        self.current.extend_from_slice(cmd.as_bytes());
        self.y = y_pos - gap;
    }

    fn draw_table_row(
        &mut self,
        cells: &[(&str, bool, (f32, f32, f32))],
        col_pcts: &[f32],
        font_size: f32,
        bg: Option<(f32, f32, f32)>,
    ) {
        let row_h = font_size + 8.0;
        self.ensure_space(row_h + 2.0);
        let y_bottom = self.y - row_h;
        let total_w = self.content_width();

        if let Some((r, g, b)) = bg {
            let cmd = format!(
                "{r:.3} {g:.3} {b:.3} rg {:.2} {:.2} {:.2} {:.2} re f\n",
                self.margin, y_bottom, total_w, row_h
            );
            self.current.extend_from_slice(cmd.as_bytes());
        }

        // Borde sutil inferior
        let border = format!(
            "0.85 0.88 0.92 RG 0.5 w {:.2} {:.2} m {:.2} {:.2} l S\n",
            self.margin,
            y_bottom,
            self.margin + total_w,
            y_bottom
        );
        self.current.extend_from_slice(border.as_bytes());

        let mut x = self.margin;
        for (idx, &(text, bold, rgb)) in cells.iter().enumerate() {
            let pct = col_pcts.get(idx).copied().unwrap_or(10.0);
            let col_w = total_w * pct / 100.0;
            let max_chars = ((col_w - 6.0) / (font_size * 0.52)).max(4.0) as usize;
            let clipped = truncate_chars(text, max_chars);
            let font = if bold { "/F2" } else { "/F1" };
            let encoded = encode_pdf_string(&clipped);
            let cmd = format!(
                "BT {:.3} {:.3} {:.3} rg {} {:.1} Tf {:.2} {:.2} Td ({}) Tj ET\n",
                rgb.0,
                rgb.1,
                rgb.2,
                font,
                font_size,
                x + 3.0,
                y_bottom + 4.0,
                encoded
            );
            self.current.extend_from_slice(cmd.as_bytes());
            x += col_w;
        }
        self.y = y_bottom;
    }

    fn space(&mut self, pts: f32) {
        self.y -= pts;
    }

    fn finish(mut self) -> Vec<u8> {
        if !self.current.is_empty() || self.pages.is_empty() {
            self.pages.push(self.current);
        }

        // Objetos:
        // 1: Catalog
        // 2: Pages
        // 3: Font F1 (Helvetica)
        // 4: Font F2 (Helvetica-Bold)
        // 5 + 2*i: Page i
        // 6 + 2*i: Content stream i
        let mut objects: Vec<Vec<u8>> = Vec::new();
        objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());

        let kids: Vec<String> = (0..self.pages.len())
            .map(|i| format!("{} 0 R", 5 + 2 * i))
            .collect();
        objects.push(
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                self.pages.len()
            )
            .into_bytes(),
        );
        objects.push(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        );
        objects.push(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        );

        for (i, stream) in self.pages.into_iter().enumerate() {
            let content_obj_num = 6 + 2 * i;
            let page_obj = format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.0} {:.0}] /Contents {} 0 R /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>",
                self.width, self.height, content_obj_num
            );
            objects.push(page_obj.into_bytes());

            let mut stream_obj = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
            stream_obj.extend_from_slice(&stream);
            stream_obj.extend_from_slice(b"endstream");
            objects.push(stream_obj);
        }

        let mut out: Vec<u8> = Vec::with_capacity(4096);
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        let mut offsets: Vec<usize> = Vec::with_capacity(objects.len());
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(obj);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_offset
            )
            .as_bytes(),
        );
        out
    }
}

fn encode_pdf_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        let b: u8 = match ch {
            '\u{2014}' => 0x97, // em-dash — in WinAnsi
            '\u{2013}' => 0x96, // en-dash – in WinAnsi
            '\u{00B7}' => 0xB7, // middle dot ·
            '\u{00AB}' => 0xAB,
            '\u{00BB}' => 0xBB,
            c if (c as u32) <= 0xFF => c as u8,
            _ => b'?',
        };
        match b {
            b'\\' => out.push_str("\\\\"),
            b'(' => out.push_str("\\("),
            b')' => out.push_str("\\)"),
            0x20..=0x7E => out.push(b as char),
            other => out.push_str(&format!("\\{other:03o}")),
        }
    }
    out
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('.');
        t
    }
}

pub fn pdf_simple(titulo: &str, linea: &str) -> Vec<u8> {
    let mut doc = PdfDoc::new(false, 72.0);
    doc.draw_line_text(titulo, 20.0, true, PRIMARY_RGB, 14.0);
    doc.draw_line_text(linea, 13.0, false, DARK_RGB, 8.0);
    doc.finish()
}

fn fmt_nota(nota: Option<f32>) -> String {
    match nota {
        Some(n) => format!("{n:.1}").replace('.', ","),
        None => "—".to_string(),
    }
}

fn fmt_desempeno(d: Option<&str>) -> &'static str {
    match d {
        Some("SUPERIOR") => "Superior",
        Some("ALTO") => "Alto",
        Some("BASICO") => "Básico",
        Some(_) => "Bajo",
        None => "—",
    }
}

fn fmt_estado(e: EstadoNota) -> &'static str {
    match e {
        EstadoNota::Pendiente => "Pendiente",
        EstadoNota::EnCurso => "En curso",
        EstadoNota::Entregada => "Por revisar",
        EstadoNota::Calificada => "Calificada",
        EstadoNota::Vencida => "No entregó",
    }
}

fn texto_alcance(
    periodo: Option<&PeriodoResumen>,
    periodos: &[PeriodoResumen],
    ponderado: bool,
) -> String {
    if let Some(p) = periodo {
        format!("{} ({} a {})", p.nombre, p.fecha_inicio, p.fecha_fin)
    } else if ponderado && !periodos.is_empty() {
        let lista: Vec<String> = periodos
            .iter()
            .map(|p| format!("{} {} %", p.nombre, p.porcentaje))
            .collect();
        format!("Año lectivo · nota final ponderada: {}", lista.join(", "))
    } else {
        "Todas las actividades (sin periodos académicos configurados)".to_string()
    }
}

pub fn boletin_pdf(b: &Boletin) -> Vec<u8> {
    let mut doc = PdfDoc::new(false, 36.0);
    doc.draw_line_text("Boletín de calificaciones", 16.0, true, PRIMARY_RGB, 6.0);
    doc.draw_line_text(
        &format!(
            "{}  ·  Identificación {}  ·  Curso {}",
            b.estudiante, b.identificacion, b.curso
        ),
        10.0,
        false,
        DARK_RGB,
        4.0,
    );
    doc.draw_line_text(
        &texto_alcance(b.periodo.as_ref(), &b.periodos, b.ponderado),
        10.0,
        true,
        DARK_RGB,
        4.0,
    );
    doc.draw_line_text(
        &format!(
            "Generado el {}  ·  Nota mínima aprobatoria {}",
            b.generado_en.format("%d/%m/%Y %H:%M"),
            fmt_nota(Some(b.nota_minima_aprobatoria))
        ),
        9.0,
        false,
        MUTED_RGB,
        12.0,
    );

    // Tabla 1: Resumen
    let w1 = [34.0, 26.0, 12.0, 14.0, 14.0];
    doc.draw_table_row(
        &[
            ("Materia", true, (1.0, 1.0, 1.0)),
            ("Profesor", true, (1.0, 1.0, 1.0)),
            ("Promedio", true, (1.0, 1.0, 1.0)),
            ("Desempeño", true, (1.0, 1.0, 1.0)),
            ("Fallas", true, (1.0, 1.0, 1.0)),
        ],
        &w1,
        9.0,
        Some(PRIMARY_RGB),
    );
    for m in &b.materias {
        let prom_str = fmt_nota(m.promedio);
        let fallas_str = m.asistencia.ausencias.to_string();
        let color_nota = if m.promedio.is_some_and(|v| v < b.nota_minima_aprobatoria) {
            RED_RGB
        } else {
            DARK_RGB
        };
        doc.draw_table_row(
            &[
                (&m.materia, false, DARK_RGB),
                (&m.profesor, false, DARK_RGB),
                (&prom_str, true, color_nota),
                (fmt_desempeno(m.desempeno.as_deref()), false, DARK_RGB),
                (&fallas_str, false, DARK_RGB),
            ],
            &w1,
            9.0,
            None,
        );
    }
    let pg = fmt_nota(b.promedio_general);
    doc.draw_table_row(
        &[
            ("Promedio general", true, DARK_RGB),
            ("", false, DARK_RGB),
            (&pg, true, PRIMARY_RGB),
            (fmt_desempeno(b.desempeno_general.as_deref()), true, DARK_RGB),
            ("", false, DARK_RGB),
        ],
        &w1,
        9.0,
        Some(GRAY_BG),
    );

    // Tabla 2: Promedio por periodo (si ponderado)
    if b.ponderado && !b.periodos.is_empty() {
        doc.space(12.0);
        doc.draw_line_text("Promedio por periodo", 11.0, true, PRIMARY_RGB, 6.0);
        let n = b.periodos.len();
        let per_w = 58.0 / n as f32;
        let mut widths = vec![30.0];
        widths.extend(std::iter::repeat_n(per_w, n));
        widths.push(12.0);

        let mut hdr_strings = vec!["Materia".to_string()];
        for pr in &b.periodos {
            hdr_strings.push(format!("{} ({}%)", pr.nombre, pr.porcentaje));
        }
        hdr_strings.push("Final".to_string());
        let hdr_cells: Vec<(&str, bool, (f32, f32, f32))> = hdr_strings
            .iter()
            .map(|s| (s.as_str(), true, (1.0, 1.0, 1.0)))
            .collect();
        doc.draw_table_row(&hdr_cells, &widths, 8.5, Some(PRIMARY_RGB));

        for m in &b.materias {
            let mut row_strings = vec![m.materia.clone()];
            for np in &m.periodos {
                row_strings.push(fmt_nota(np.promedio));
            }
            row_strings.push(fmt_nota(m.promedio));
            let row_cells: Vec<(&str, bool, (f32, f32, f32))> = row_strings
                .iter()
                .enumerate()
                .map(|(i, s)| (s.as_str(), i == row_strings.len() - 1, DARK_RGB))
                .collect();
            doc.draw_table_row(&row_cells, &widths, 8.5, None);
        }
    }

    // Tablas por materia
    let w3 = [44.0, 14.0, 16.0, 12.0, 14.0];
    for m in &b.materias {
        if m.actividades.is_empty() {
            continue;
        }
        doc.space(12.0);
        doc.draw_line_text(&m.materia, 11.0, true, PRIMARY_RGB, 4.0);
        doc.draw_table_row(
            &[
                ("Actividad", true, (1.0, 1.0, 1.0)),
                ("Tipo", true, (1.0, 1.0, 1.0)),
                ("Entrega", true, (1.0, 1.0, 1.0)),
                ("Nota", true, (1.0, 1.0, 1.0)),
                ("Estado", true, (1.0, 1.0, 1.0)),
            ],
            &w3,
            8.5,
            Some(PRIMARY_RGB),
        );
        for a in &m.actividades {
            let fecha = a
                .fecha_entrega
                .map(|d| d.to_string())
                .unwrap_or_else(|| "-".to_string());
            let nota_s = fmt_nota(a.nota);
            doc.draw_table_row(
                &[
                    (&a.titulo, false, DARK_RGB),
                    (&a.tipo, false, DARK_RGB),
                    (&fecha, false, DARK_RGB),
                    (&nota_s, true, DARK_RGB),
                    (fmt_estado(a.estado), false, DARK_RGB),
                ],
                &w3,
                8.5,
                None,
            );
        }
    }

    doc.finish()
}

pub fn planilla_pdf(p: &Planilla) -> Vec<u8> {
    let mut doc = PdfDoc::new(true, 24.0);
    doc.draw_line_text(
        &format!("Planilla de notas · {} · {}", p.materia, p.curso),
        14.0,
        true,
        PRIMARY_RGB,
        4.0,
    );
    doc.draw_line_text(
        &texto_alcance(p.periodo.as_ref(), &p.periodos, p.ponderado),
        9.5,
        true,
        DARK_RGB,
        4.0,
    );
    doc.draw_line_text(
        &format!(
            "Generado el {}  ·  Promedio del curso {}  ·  Aprobados {}  ·  Reprobados {}",
            p.generado_en.format("%d/%m/%Y %H:%M"),
            fmt_nota(p.promedio_curso),
            p.aprobados,
            p.reprobados
        ),
        8.5,
        false,
        MUTED_RGB,
        10.0,
    );

    let n = p.actividades.len();
    let mut widths = vec![22.0];
    if n > 0 {
        let w = 60.0 / n as f32;
        widths.extend(std::iter::repeat_n(w, n));
    }
    widths.extend([6.0, 7.0, 5.0]);

    let mut hdr_strings = vec!["Estudiante".to_string()];
    for a in &p.actividades {
        hdr_strings.push(a.titulo.clone());
    }
    hdr_strings.extend(["Prom.".into(), "Desempeño".into(), "Fallas".into()]);
    let hdr_cells: Vec<(&str, bool, (f32, f32, f32))> = hdr_strings
        .iter()
        .map(|s| (s.as_str(), true, (1.0, 1.0, 1.0)))
        .collect();
    doc.draw_table_row(&hdr_cells, &widths, 8.0, Some(PRIMARY_RGB));

    for f in &p.estudiantes {
        let mut row_vals = vec![(f.estudiante.clone(), false, DARK_RGB)];
        for c in &f.notas {
            let txt = if let Some(n) = c.nota {
                fmt_nota(Some(n))
            } else if c.estado == EstadoNota::Vencida {
                "No entregó".to_string()
            } else {
                "—".to_string()
            };
            let color = if c.nota.is_some_and(|v| v < p.nota_minima_aprobatoria)
                || c.estado == EstadoNota::Vencida
            {
                RED_RGB
            } else {
                DARK_RGB
            };
            row_vals.push((txt, false, color));
        }
        let pcol = if f.promedio.is_some_and(|v| v < p.nota_minima_aprobatoria) {
            RED_RGB
        } else {
            DARK_RGB
        };
        row_vals.push((fmt_nota(f.promedio), true, pcol));
        row_vals.push((fmt_desempeno(f.desempeno.as_deref()).to_string(), false, DARK_RGB));
        row_vals.push((f.ausencias.to_string(), false, DARK_RGB));

        let refs: Vec<(&str, bool, (f32, f32, f32))> = row_vals
            .iter()
            .map(|(s, b, c)| (s.as_str(), *b, *c))
            .collect();
        doc.draw_table_row(&refs, &widths, 8.0, None);
    }

    let mut footer_vals = vec!["Promedio por actividad".to_string()];
    for a in &p.actividades {
        footer_vals.push(fmt_nota(a.promedio));
    }
    footer_vals.push(fmt_nota(p.promedio_curso));
    footer_vals.push(String::new());
    footer_vals.push(String::new());
    let footer_cells: Vec<(&str, bool, (f32, f32, f32))> = footer_vals
        .iter()
        .map(|s| (s.as_str(), true, DARK_RGB))
        .collect();
    doc.draw_table_row(&footer_cells, &widths, 8.0, Some(GRAY_BG));

    doc.finish()
}

pub fn planilla_excel(p: &Planilla) -> AppResult<Vec<u8>> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Notas")
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;
    ws.set_freeze_panes(4, 2)
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;

    let bold = Format::new().set_bold();
    let header_fmt = Format::new()
        .set_bold()
        .set_text_wrap()
        .set_background_color(Color::RGB(0xE2E8F0))
        .set_align(FormatAlign::Center);
    let num_ok = Format::new().set_num_format("0.0");
    let num_bad = Format::new()
        .set_num_format("0.0")
        .set_font_color(Color::RGB(0xB91C1C));
    let red_text = Format::new().set_font_color(Color::RGB(0xB91C1C));

    let last_col = std::cmp::max(3, p.actividades.len() + 4) as u16;
    ws.merge_range(
        0,
        0,
        0,
        last_col,
        &format!("Planilla de notas · {} · {}", p.materia, p.curso),
        &bold,
    )
    .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;

    ws.write_string(
        1,
        0,
        format!(
            "Generado el {} · Nota mínima {:.1}",
            p.generado_en.format("%d/%m/%Y %H:%M"),
            p.nota_minima_aprobatoria
        ),
    )
    .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;

    // Encabezados en fila 3
    let mut col = 0u16;
    ws.write_string_with_format(3, col, "Estudiante", &header_fmt)
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;
    ws.set_column_width(col, 30.0).ok();
    col += 1;

    ws.write_string_with_format(3, col, "Identificación", &header_fmt)
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;
    ws.set_column_width(col, 15.0).ok();
    col += 1;

    for a in &p.actividades {
        ws.write_string_with_format(3, col, format!("{} ({})", a.titulo, a.tipo), &header_fmt)
            .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;
        ws.set_column_width(col, 14.0).ok();
        col += 1;
    }

    for title in ["Promedio", "Desempeño", "Fallas"] {
        ws.write_string_with_format(3, col, title, &header_fmt)
            .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;
        ws.set_column_width(col, 14.0).ok();
        col += 1;
    }

    for (idx, f) in p.estudiantes.iter().enumerate() {
        let row = (4 + idx) as u32;
        let mut c = 0u16;
        ws.write_string(row, c, &f.estudiante).ok();
        c += 1;
        ws.write_string(row, c, &f.identificacion).ok();
        c += 1;
        for celda in &f.notas {
            if let Some(n) = celda.nota {
                let fmt = if n < p.nota_minima_aprobatoria {
                    &num_bad
                } else {
                    &num_ok
                };
                ws.write_number_with_format(row, c, n as f64, fmt).ok();
            } else if celda.estado == EstadoNota::Vencida {
                ws.write_string_with_format(row, c, "No entregó", &red_text)
                    .ok();
            }
            c += 1;
        }
        if let Some(prom) = f.promedio {
            let fmt = if prom < p.nota_minima_aprobatoria {
                &num_bad
            } else {
                &num_ok
            };
            ws.write_number_with_format(row, c, prom as f64, fmt).ok();
        }
        c += 1;
        ws.write_string(row, c, fmt_desempeno(f.desempeno.as_deref()))
            .ok();
        c += 1;
        ws.write_number(row, c, f.ausencias as f64).ok();
    }

    wb.save_to_buffer()
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))
}

pub fn resultados_pdf(titulo_actividad: &str, filas: &[(String, Option<f32>)]) -> Vec<u8> {
    let mut doc = PdfDoc::new(false, 36.0);
    doc.draw_line_text(
        &format!("Resultados de la Actividad: {titulo_actividad}"),
        15.0,
        true,
        PRIMARY_RGB,
        10.0,
    );
    let widths = [70.0, 30.0];
    doc.draw_table_row(
        &[
            ("Estudiante", true, (1.0, 1.0, 1.0)),
            ("Calificación", true, (1.0, 1.0, 1.0)),
        ],
        &widths,
        10.0,
        Some(PRIMARY_RGB),
    );
    for (nombre, nota) in filas {
        let nota_s = nota
            .map(|n| format!("{n:.2}"))
            .unwrap_or_else(|| "0.00".to_string());
        doc.draw_table_row(
            &[(nombre.as_str(), false, DARK_RGB), (&nota_s, false, DARK_RGB)],
            &widths,
            9.5,
            None,
        );
    }
    doc.finish()
}

pub fn resultados_excel(filas: &[(String, Option<f32>)]) -> AppResult<Vec<u8>> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Resultados")
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))?;
    let header_fmt = Format::new()
        .set_bold()
        .set_background_color(Color::RGB(0xDBEAFE));
    ws.write_string_with_format(0, 0, "Estudiante", &header_fmt).ok();
    ws.write_string_with_format(0, 1, "Calificación", &header_fmt).ok();
    ws.set_column_width(0, 28.0).ok();
    ws.set_column_width(1, 16.0).ok();
    for (idx, (nombre, nota)) in filas.iter().enumerate() {
        let row = (idx + 1) as u32;
        ws.write_string(row, 0, nombre).ok();
        if let Some(n) = nota {
            ws.write_number(row, 1, *n as f64).ok();
        }
    }
    wb.save_to_buffer()
        .map_err(|e| AppError::with_message(ErrorCode::REPORTE_NO_GENERADO, e.to_string()))
}

pub fn promedios_pdf(curso_id: i64, materia_id: i64, filas: &[(i64, f64)]) -> Vec<u8> {
    let mut doc = PdfDoc::new(false, 36.0);
    doc.draw_line_text("Reporte de Promedios", 16.0, true, PRIMARY_RGB, 6.0);
    doc.draw_line_text(
        &format!("Curso: {curso_id} | Materia: {materia_id}"),
        10.0,
        false,
        MUTED_RGB,
        10.0,
    );
    let widths = [50.0, 50.0];
    doc.draw_table_row(
        &[
            ("Actividad ID", true, (1.0, 1.0, 1.0)),
            ("Promedio", true, (1.0, 1.0, 1.0)),
        ],
        &widths,
        10.0,
        Some(PRIMARY_RGB),
    );
    for (aid, avg) in filas {
        let id_s = aid.to_string();
        let avg_s = format!("{avg:.2}");
        doc.draw_table_row(
            &[(&id_s, false, DARK_RGB), (&avg_s, false, DARK_RGB)],
            &widths,
            9.5,
            None,
        );
    }
    doc.finish()
}

pub fn estudiantes_csv(filas: &[(i64, String, String, String)]) -> String {
    let mut out = String::from("ID,Nombre,Correo,Estado\n");
    for (idx, (id, nombre, correo, estado)) in filas.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{id},\"{nombre}\",{correo},{estado}"));
    }
    out
}

pub fn sanitize_filename_segment(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}
