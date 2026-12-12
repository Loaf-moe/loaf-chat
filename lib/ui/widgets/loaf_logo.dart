/// The loaf logo: a cat loaf followed by a round dot.
///
/// The outline is the design system's Logo mark, in its own 59 by 46.5 box
/// cropped to the outline, so centring the box centres the mark.
library;

import 'package:flutter/material.dart';

import '../theme/loaf_theme.dart';

const _markWidth = 59.0;
const _markHeight = 46.5;

/// The cat. Its closed eyes are holes, so whatever is behind shows through.
final Path _cat = Path()
  ..fillType = PathFillType.evenOdd
  ..moveTo(8.12, 0.05)
  ..arcToPoint(
    const Offset(7.02, 1.3),
    radius: const Radius.circular(1.5),
    clockwise: false,
  )
  ..lineTo(5.08, 15.83)
  ..cubicTo(2.01, 18.64, 0, 22.87, 0, 28)
  ..lineTo(0, 41)
  ..cubicTo(0, 44.02, 2.48, 46.5, 5.5, 46.5)
  ..lineTo(39.5, 46.5)
  ..cubicTo(42.52, 46.5, 45, 44.02, 45, 41)
  ..lineTo(45, 28)
  ..cubicTo(45, 22.87, 42.99, 18.64, 39.92, 15.83)
  ..lineTo(37.98, 1.3)
  ..arcToPoint(
    const Offset(35.31, 0.59),
    radius: const Radius.circular(1.5),
    clockwise: false,
  )
  ..lineTo(27.76, 10.5)
  ..lineTo(17.24, 10.5)
  ..lineTo(9.69, 0.59)
  ..arcToPoint(
    const Offset(8.12, 0.05),
    radius: const Radius.circular(1.5),
    clockwise: false,
  )
  ..close()
  ..moveTo(10.62, 28.12)
  ..arcToPoint(
    const Offset(10.62, 29.89),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..cubicTo(11.93, 31.2, 13.42, 32, 15, 32)
  ..cubicTo(16.58, 32, 18.07, 31.2, 19.38, 29.88)
  ..arcToPoint(
    const Offset(19.38, 28.11),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..arcToPoint(
    const Offset(17.61, 28.11),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..cubicTo(16.6, 29.13, 15.75, 29.5, 15, 29.5)
  ..cubicTo(14.25, 29.5, 13.4, 29.13, 12.38, 28.12)
  ..arcToPoint(
    const Offset(10.61, 28.12),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..close()
  ..moveTo(25.62, 28.12)
  ..arcToPoint(
    const Offset(25.62, 29.89),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..cubicTo(26.93, 31.2, 28.42, 32, 30, 32)
  ..cubicTo(31.58, 32, 33.07, 31.2, 34.38, 29.88)
  ..arcToPoint(
    const Offset(34.38, 28.11),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..arcToPoint(
    const Offset(32.61, 28.11),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..cubicTo(31.6, 29.13, 30.75, 29.5, 30, 29.5)
  ..cubicTo(29.25, 29.5, 28.4, 29.13, 27.38, 28.12)
  ..arcToPoint(
    const Offset(25.61, 28.12),
    radius: const Radius.circular(1.25),
    clockwise: false,
  )
  ..close();

/// The cat and its dot, [width] across.
class LoafMark extends StatelessWidget {
  const LoafMark({
    super.key,
    required this.width,
    required this.cat,
    required this.dot,
  });

  final double width;
  final Color cat;
  final Color dot;

  @override
  Widget build(BuildContext context) => CustomPaint(
    size: Size(width, width * _markHeight / _markWidth),
    painter: _MarkPainter(cat, dot),
  );
}

class _MarkPainter extends CustomPainter {
  const _MarkPainter(this.cat, this.dot);

  final Color cat;
  final Color dot;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / _markWidth);
    canvas.drawPath(_cat, Paint()..color = cat);
    canvas.drawCircle(const Offset(53.75, 41.25), 5.25, Paint()..color = dot);
  }

  @override
  bool shouldRepaint(_MarkPainter old) => old.cat != cat || old.dot != dot;
}

/// The app icon: the mark centred on a rounded tile, [size] on a side.
class LoafIconTile extends StatelessWidget {
  const LoafIconTile({
    super.key,
    required this.size,
    required this.colors,
    this.shadow,
  });

  final double size;
  final LoafLogoColors colors;
  final List<BoxShadow>? shadow;

  @override
  Widget build(BuildContext context) => Container(
    width: size,
    height: size,
    alignment: Alignment.center,
    decoration: BoxDecoration(
      color: colors.tile,
      borderRadius: BorderRadius.circular(size * 0.28),
      boxShadow: shadow,
    ),
    child: LoafMark(width: size * 0.66, cat: colors.glyph, dot: colors.dot),
  );
}
