import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/rules/mail_rule.dart';
import 'package:celestial_mail/core/theme/celestial_colors.dart';
import 'package:celestial_mail/core/theme/theme_provider.dart';
import 'package:celestial_mail/core/widgets/receiving_account_badge.dart';
import 'package:celestial_mail/core/widgets/wallpaper_scrim.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('ThemeSettings provides distinct Light and Dark defaults', () {
    final dark = ThemeSettings.defaultsFor(ThemeMode.dark);
    final light = ThemeSettings.defaultsFor(ThemeMode.light);

    expect(dark.themeMode, ThemeMode.dark);
    expect(light.themeMode, ThemeMode.light);
    expect(dark.overlayDarkness, greaterThan(light.overlayDarkness));
    expect(dark.vignetteIntensity, greaterThan(light.vignetteIntensity));
    expect(dark.hasActiveWallpaper, isTrue);

    final none = dark.copyWith(wallpaper: CelestialWallpaper.none);
    expect(none.hasActiveWallpaper, isFalse);
    expect(
      none.panelColor(
        CelestialThemePalette.dark,
        CelestialColors.darkSurface,
        showWallpaperInArea: true,
      ),
      CelestialColors.darkSurface,
    );
  });

  testWidgets('WallpaperCanvas renders presets and vignette without error', (
    tester,
  ) async {
    final settings = ThemeSettings.defaultsFor(ThemeMode.dark).copyWith(
      wallpaper: CelestialWallpaper.nebula,
      blurIntensity: 8.0,
      wallpaperOpacity: 0.8,
      vignetteIntensity: 0.6,
      overlayDarkness: 0.4,
    );
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 300,
            height: 200,
            child: WallpaperCanvas(
              settings: settings,
              isDark: true,
              basePageColor: CelestialColors.darkPage,
            ),
          ),
        ),
      ),
    );
    expect(find.byType(WallpaperCanvas), findsOneWidget);
  });

  testWidgets(
    'ReceivingAccountBadge renders name, email, and connection type',
    (tester) async {
      const account = EmailAccount(
        id: 'acc_1',
        displayName: 'Abhinav',
        emailAddress: 'nx@example.org',
        providerType: ProviderType.genericPop3,
        authMode: AuthMode.plainPassword,
        incomingProtocol: 'pop3',
      );
      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(
            body: ReceivingAccountBadge(account: account, showPrefix: true),
          ),
        ),
      );
      expect(find.text('Received by: '), findsOneWidget);
      expect(find.text('Abhinav | nx@example.org | POP3'), findsOneWidget);

      await tester.tap(find.text('Abhinav | nx@example.org | POP3'));
      await tester.pumpAndSettle();
      expect(find.text('Incoming Server'), findsNothing);
      expect(find.text('Close'), findsOneWidget);
    },
  );

  test('MailRule serializes and deserializes multi-condition AND/OR rules', () {
    const rule = MailRule(
      id: 'r1',
      name: 'Invoices',
      enabled: true,
      priority: 1,
      matchAll: false,
      conditions: [
        RuleCondition(
          field: RuleConditionField.senderDomain,
          operator: RuleConditionOperator.equals,
          value: 'stripe.com',
        ),
        RuleCondition(field: RuleConditionField.hasAttachment, value: 'true'),
      ],
      actions: [
        RuleAction(type: RuleActionType.star),
        RuleAction(type: RuleActionType.moveToFolder, value: 'fld_invoices'),
      ],
      stopProcessing: true,
    );
    final roundTrip = MailRule.fromJson(rule.toJson());
    expect(roundTrip.id, 'r1');
    expect(roundTrip.matchAll, isFalse);
    expect(roundTrip.conditions.length, 2);
    expect(roundTrip.actions.length, 2);
    expect(roundTrip.stopProcessing, isTrue);
  });
}
